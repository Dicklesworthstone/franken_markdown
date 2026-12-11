//! The `fmd` command-line surface (only compiled with the `cli` feature). This
//! is the single shared entrypoint for both the long-name binary and the short
//! `fmd` alias.

use std::io::{Error, ErrorKind as IoErrorKind, IsTerminal, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum, error::ErrorKind};

mod font_coverage;
pub(crate) mod host_fonts;
pub(crate) mod page_budget;
pub(crate) mod pdf_spacing;
pub(crate) mod protected_paths;
pub(crate) mod remote_images;
mod verify_options;
mod verify_sources;
pub(crate) use crate::source_origins;

#[cfg(test)]
use crate::parse_markdown;
#[cfg(test)]
use remote_images::{curl_remote_image_args, wget_remote_image_args};
use remote_images::{fetch_remote_image, remote_image_url};

use crate::ast::{Block, Document, Inline};
use crate::config::{CONFIG_KEYS, FmdConfig, config_path};
use crate::watch::{
    DEFAULT_INTERVAL_MS, PollWatcher, Route, SystemClock, bind_loopback, collect_watch_paths,
    expand_md_directory, render_response, route_for, sse_preamble, sse_reload_event,
};
use crate::{
    FontAssetSlot, FontAssets, FontFamily, FontScale, HtmlFontFormat, HtmlOptions, PdfAMode,
    PdfASettings, PdfEmitOptions, PdfImageAsset, PdfOptions, PdfRenderOutput, RenderError,
    RenderWarning, SystemAppearance, Theme, render_html_document,
    render_pdf_document_with_diagnostics,
};
use host_fonts::{HostFontError, HostFonts};

const DEFAULT_MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_MAX_PDF_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const DEFAULT_REMOTE_IMAGE_TIMEOUT_SECS: u64 = 20;
/// Caller-supplied stylesheets are inlined into `<style>`; a multi-gigabyte
/// sheet is an unmetered read. 1 MiB is far larger than any real theme CSS.
const MAX_STYLESHEET_BYTES: u64 = 1024 * 1024;

/// franken_markdown — Markdown to beautiful all-in-one HTML & tiny PDF.
#[derive(Parser)]
#[command(
    name = "fmd",
    version,
    about,
    long_about = "fmd converts Markdown files, stdin, or raw Markdown text into attractive self-contained HTML and compact deterministic PDF. The PDF path embeds curated per-document font subsets, uses Knuth-Plass paragraph breaking, applies deterministic discretionary hyphenation/justification for body paragraphs, and paginates with keep-with-next headings, widow/orphan control and page-bottom footnotes.\n\nFirst tries that work:\n  fmd README.md\n  fmd - < README.md\n  fmd --text '# Hello' --out hello.html\n  fmd --text '# Hello' --out - > hello.html\n  fmd render README.md --to both --out README.html\n  fmd config show --json\n  fmd capabilities --json\n  fmd robot-docs guide\n  fmd watch README.md --out README.html\n  fmd --robot-triage"
)]
struct Cli {
    /// Emit stable machine-readable JSON for command metadata/status.
    #[arg(long, global = true)]
    json: bool,
    /// Disable human color/decorative terminal output. Accepted for env parity;
    /// current output is already plain.
    #[arg(long, global = true)]
    no_color: bool,
    /// Ignore native config files for this invocation.
    #[arg(long, global = true)]
    no_config: bool,
    /// Print one machine-readable triage envelope: quick reference, health,
    /// commands, and next recommended actions.
    #[arg(long, global = true)]
    robot_triage: bool,
    /// Command to run. If omitted, fmd prints help and exits successfully.
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Command {
    /// Render a Markdown file (or stdin) to HTML and/or PDF.
    Render(RenderArgs),
    /// Print the stable machine-readable command and feature contract.
    Capabilities,
    /// Print in-tool documentation written for coding agents.
    RobotDocs(RobotDocsArgs),
    /// Check a rendered document: text layer, internal anchors, warnings,
    /// overflow — machine-readable JSON on stdout (beads yo83).
    Verify(VerifyArgs),
    /// Rebuild when the Markdown file, `--css`, or referenced local assets change.
    Watch(WatchArgs),
    /// Check local build/runtime capabilities and report implementation status.
    Doctor(DoctorArgs),
    /// Read or edit native fmd config (never used by the WASM/core library).
    Config(ConfigArgs),
    /// Analyze document intelligence: word counts, reading/speaking time,
    /// Flesch readability scores, heading outline, and structural health checks.
    Stats(StatsArgs),
    /// Compare two Markdown documents and render semantic visual diff (HTML, JSON).
    Diff(DiffArgs),
    /// Assemble a directory of Markdown files into a unified HTML site and/or a
    /// single PDF book (global outline, continuous page numbers).
    Book(crate::book::native::BookArgs),
    /// Render many Markdown inputs in parallel under a bounded worker budget
    /// (native-only; Asupersync-backed). See docs/BATCH_ORCHESTRATION.md.
    #[cfg(feature = "batch")]
    Batch(BatchArgs),
    /// Run Model Context Protocol (MCP) stdio server exposing tools for agents.
    #[cfg(feature = "mcp")]
    Mcp(McpArgs),
}

#[derive(Args)]
struct DiffArgs {
    /// Old / base Markdown file.
    #[arg(value_name = "OLD_FILE")]
    old_file: PathBuf,
    /// New / updated Markdown file.
    #[arg(value_name = "NEW_FILE")]
    new_file: PathBuf,
    /// Output file path (defaults to stdout for HTML).
    #[arg(short, long, value_name = "OUT")]
    out: Option<PathBuf>,
    /// Emit machine-readable JSON diff to stdout.
    #[arg(long)]
    json: bool,
    /// Authoring dialect for both revisions: commonmark-gfm or gfm-plus.
    /// Omission inherits the native profile configuration.
    #[arg(long, value_name = "PROFILE")]
    profile: Option<String>,
    /// Expand includes in each revision before comparing, using its own directory.
    /// Omission compares the original source text without reading included files.
    #[arg(long)]
    expand_includes: bool,
    /// Maximum bytes per source and expanded revision (default 64 MiB).
    #[arg(long, default_value_t = DEFAULT_MAX_INPUT_BYTES)]
    max_input_bytes: u64,
}

#[derive(Args)]
struct StatsArgs {
    /// Markdown input file (or '-' for stdin).
    #[arg(value_name = "INPUT", default_value = "-")]
    input: PathBuf,
    /// Raw Markdown text to analyze (alternative to input file).
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
    text: Option<String>,
    /// Emit machine-readable JSON stats to stdout.
    #[arg(long)]
    json: bool,
    /// Authoring dialect to analyze: commonmark-gfm or gfm-plus.
    /// Omission inherits the native profile configuration.
    #[arg(long, value_name = "PROFILE")]
    profile: Option<String>,
    /// Analyze the expanded document, including selected and nested sources.
    /// Omission analyzes the original source without reading included files.
    #[arg(long)]
    expand_includes: bool,
    /// Maximum bytes per source and expanded document (default 64 MiB).
    #[arg(long, default_value_t = DEFAULT_MAX_INPUT_BYTES)]
    max_input_bytes: u64,
}

#[cfg(feature = "batch")]
#[derive(Args)]
struct BatchArgs {
    /// Markdown files and/or directories (recursed for `*.md`/`*.markdown`).
    #[arg(required = true)]
    inputs: Vec<PathBuf>,
    /// Which output(s) to produce for every input.
    #[arg(long, value_enum, default_value_t = Target::Html)]
    to: Target,
    /// Directory for outputs (default: alongside each input).
    #[arg(long)]
    out_dir: Option<PathBuf>,
    /// Worker cap (default: derive from CPUs and the batch mode).
    #[arg(long)]
    workers: Option<usize>,
    /// Sizing mode: `interactive` reserves CPU headroom; `throughput` uses all.
    #[arg(long, value_enum, default_value_t = BatchModeArg::Interactive)]
    batch_mode: BatchModeArg,
    /// Soft memory ceiling in bytes. Enforced as a static concurrency cap
    /// (bytes / 64 MiB-per-job), NOT by measuring real resident memory.
    #[arg(long)]
    mem_budget: Option<u64>,
    /// Wall-clock deadline in seconds (best-effort). Stops pending remote-image
    /// downloads and skips remaining files. The render core never checkpoints
    /// mid-file, so an already-rendering file runs to completion. A cancelled
    /// image-preparation job preserves its previous outputs and is skipped.
    #[arg(long)]
    timeout: Option<u64>,
    /// Refuse any single input larger than this many bytes (default 64 MiB),
    /// recording it as a failed entry, so a large tree cannot exhaust memory.
    #[arg(long, default_value_t = DEFAULT_MAX_INPUT_BYTES)]
    max_input_bytes: u64,
    /// Record per-file failures in the receipt instead of failing the run.
    #[arg(long)]
    continue_on_error: bool,
    /// Override the configured/default body font.
    #[arg(long, value_enum)]
    font: Option<FontArg>,
    /// Custom stylesheet that fully replaces the default theme CSS (HTML).
    #[arg(long)]
    css: Option<PathBuf>,
    /// Emit the machine-readable batch receipt JSON to stdout.
    #[arg(long)]
    json: bool,
    /// The same rendering flags as `fmd render`, applied to every input.
    #[command(flatten)]
    style: RenderStyleArgs,
}

#[cfg(feature = "mcp")]
#[derive(Args, Clone)]
struct McpArgs {
    /// Maximum Markdown input bytes accepted per tool call (default 64 MiB).
    #[arg(long, default_value_t = DEFAULT_MAX_INPUT_BYTES)]
    max_input_bytes: u64,
}

#[cfg(feature = "batch")]
#[derive(Clone, Copy, clap::ValueEnum)]
enum BatchModeArg {
    Interactive,
    Throughput,
}

#[derive(Args)]
struct VerifyArgs {
    /// Markdown file to verify (`-` reads stdin).
    #[arg(required = true)]
    input: PathBuf,
    /// Emit the stable JSON report. Implied when stdout is not a TTY (pipes,
    /// CI). On a TTY the default is a human caret report; pass `--json` to
    /// force the schema.
    #[arg(long)]
    json: bool,
    /// Markdown dialect, shared with rendering and include expansion:
    /// commonmark-gfm or gfm-plus. Omission inherits native configuration.
    #[arg(long)]
    profile: Option<String>,
    /// Explicit PDF layout and local resources for this verification report.
    #[command(flatten)]
    layout: verify_options::VerifyLayoutArgs,
    /// Maximum bytes per input/include and for the complete expanded document.
    #[arg(long, default_value_t = DEFAULT_MAX_INPUT_BYTES)]
    max_input_bytes: u64,
    /// Restrict findings to the accessibility audit (missing alt text,
    /// heading-level jumps, generic link text, headerless tables). The a11y
    /// findings also appear in the default verify report; this flag is the
    /// focused view for docs accessibility sweeps.
    #[arg(long)]
    a11y: bool,
    /// Check external http(s) links with the system curl/wget (HEAD, then a
    /// ranged GET fallback), reporting broken/redirected links. Opt-in: it
    /// touches the network, so it is NEVER part of the default verify.
    #[arg(long)]
    links: bool,
    /// Cache file for --links results (JSONL: url, status, checked_unix).
    /// Reuses entries newer than --links-ttl-secs. Default: none (no cache).
    #[arg(long, value_name = "FILE")]
    links_cache: Option<PathBuf>,
    /// Per-link timeout in seconds for --links (default 10).
    #[arg(long, default_value_t = 10)]
    links_timeout_secs: u64,
    /// Cache entry age to accept for --links (default 86400 = 1 day).
    #[arg(long, default_value_t = 86400)]
    links_ttl_secs: u64,
}

#[derive(Args, Clone)]
struct WatchArgs {
    /// Markdown file to watch (a real path; stdin cannot be polled).
    input: PathBuf,
    /// Which output(s) to produce on each rebuild.
    #[arg(long, value_enum, default_value_t = Target::Html)]
    to: Target,
    /// Output path. Required: a watch loop cannot own stdout as a document sink.
    #[arg(long, short)]
    out: PathBuf,
    /// Override the configured/default body font.
    #[arg(long, value_enum)]
    font: Option<FontArg>,
    /// Custom stylesheet watched together with the Markdown file.
    #[arg(long)]
    css: Option<PathBuf>,
    /// Poll and debounce window in milliseconds (default 300).
    #[arg(long, default_value_t = DEFAULT_INTERVAL_MS)]
    interval: u64,
    /// Extra stderr detail on each rebuild (path counts).
    #[arg(long)]
    verbose: bool,
    /// JSONL rebuild/watch events on stderr; stdout stays empty.
    #[arg(long)]
    json: bool,
    /// Serve a loopback-only HTML preview (`127.0.0.1`, OS-chosen port) with
    /// auto-reload. The reload snippet is injected only into the in-memory
    /// preview, never into `--out`.
    #[arg(long)]
    serve: bool,
    /// Take N edit-to-rebuild samples, print p95 timings on stderr, and exit.
    /// Each sample appends a marker comment to the input file. p95 of total
    /// (detect+render+serve) must be ≤ 150ms or the process exits 1 (j3e0.3).
    #[arg(long, value_name = "N")]
    measure: Option<u32>,
    /// The same rendering flags as `fmd render` (title, TOC, PDF page
    /// numbers and running headers, typography, images, fonts, ...).
    #[command(flatten)]
    style: RenderStyleArgs,
}

#[cfg(feature = "batch")]
impl From<BatchModeArg> for crate::batch::BatchMode {
    fn from(m: BatchModeArg) -> Self {
        match m {
            BatchModeArg::Interactive => crate::batch::BatchMode::Interactive,
            BatchModeArg::Throughput => crate::batch::BatchMode::Throughput,
        }
    }
}

#[derive(Args)]
struct RenderArgs {
    /// Input `.md` path, or `-` to read Markdown from stdin. If omitted, use
    /// `--text` or stdin.
    input: Option<String>,
    /// Raw Markdown text to render directly.
    #[arg(long, allow_hyphen_values = true)]
    text: Option<String>,
    /// Which output(s) to produce.
    #[arg(long, value_enum, default_value_t = Target::Html)]
    to: Target,
    /// Output path, or `-` to write one document to stdout (including PDF/EPUB).
    /// Without a path, HTML/SVG use stdout and PDF/EPUB derive a filename.
    /// Combined exports swap the extension per format and never use stdout.
    #[arg(long, short)]
    out: Option<PathBuf>,
    /// Override the configured/default body font.
    #[arg(long, value_enum)]
    font: Option<FontArg>,
    /// Path to a custom stylesheet that fully replaces the default theme CSS.
    #[arg(long)]
    css: Option<PathBuf>,
    /// Generate an interactive, self-hosting single-file HTML workspace with live editor,
    /// real-time preview, document statistics, and client-side PDF export.
    /// With PDF, EPUB, or SVG, write a sibling HTML file alongside that format.
    #[arg(long, visible_alias = "self-hosting")]
    interactive_html: bool,
    /// Write a deterministic full-content JSON search index (headings, prose,
    /// code, tables, definitions, math and notes; schema fmd-search-index-v1).
    #[arg(long, value_name = "PATH")]
    search_index: Option<PathBuf>,
    /// Maximum Markdown input bytes accepted before rendering.
    #[arg(long, default_value_t = DEFAULT_MAX_INPUT_BYTES)]
    max_input_bytes: u64,
    /// Emit a stable JSON status envelope to stderr after writing outputs.
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    style: RenderStyleArgs,
}

/// Running PDF content uses the same options in publication and verification.
#[derive(Args, Clone)]
struct PdfRunningArgs {
    /// Render running page numbers in the bottom margin of PDF pages.
    /// Sugar for `--pdf-footer-center '{page}'`; an explicit footer center wins.
    #[arg(long)]
    pdf_page_numbers: bool,
    /// PDF running header, left slot. Tokens: {page} {pages} {title} {chapter} {section} {author} {date}.
    #[arg(long, value_name = "TEXT")]
    pdf_header_left: Option<String>,
    /// PDF running header, center slot (same tokens as --pdf-header-left).
    #[arg(long, value_name = "TEXT")]
    pdf_header_center: Option<String>,
    /// PDF running header, right slot (same tokens as --pdf-header-left).
    #[arg(long, value_name = "TEXT")]
    pdf_header_right: Option<String>,
    /// PDF running footer, left slot (same tokens as --pdf-header-left).
    #[arg(long, value_name = "TEXT")]
    pdf_footer_left: Option<String>,
    /// PDF running footer, center slot (same tokens as --pdf-header-left).
    #[arg(long, value_name = "TEXT")]
    pdf_footer_center: Option<String>,
    /// PDF running footer, right slot (same tokens as --pdf-header-left).
    #[arg(long, value_name = "TEXT")]
    pdf_footer_right: Option<String>,
    /// Decorative header image destination supplied with --pdf-image DEST=PATH.
    /// The image does not need to appear in the Markdown source.
    #[arg(long, value_name = "DEST", value_parser = parse_running_image_destination)]
    pdf_header_image: Option<String>,
    /// Header image placement (default: left). Requires --pdf-header-image.
    #[arg(long, value_enum, value_name = "SIDE", requires = "pdf_header_image")]
    pdf_header_image_position: Option<RunningImagePositionArg>,
    /// Requested header image height in points; reduced to fit the margin.
    #[arg(long, value_name = "POINTS", requires = "pdf_header_image", value_parser = clap::value_parser!(u16).range(1..))]
    pdf_header_image_height_pt: Option<u16>,
    /// Decorative footer image destination supplied with --pdf-image DEST=PATH.
    #[arg(long, value_name = "DEST", value_parser = parse_running_image_destination)]
    pdf_footer_image: Option<String>,
    /// Footer image placement (default: left). Requires --pdf-footer-image.
    #[arg(long, value_enum, value_name = "SIDE", requires = "pdf_footer_image")]
    pdf_footer_image_position: Option<RunningImagePositionArg>,
    /// Requested footer image height in points; reduced to fit the margin.
    #[arg(long, value_name = "POINTS", requires = "pdf_footer_image", value_parser = clap::value_parser!(u16).range(1..))]
    pdf_footer_image_height_pt: Option<u16>,
    /// Draw a hairline under the PDF running header.
    #[arg(long)]
    pdf_header_rule: bool,
    /// Draw a hairline over the PDF running footer.
    #[arg(long)]
    pdf_footer_rule: bool,
    /// Leave PDF page 1 without running header, footer, rules or page number.
    #[arg(long)]
    pdf_running_skip_first: bool,
}

/// Rendering style flags shared by `fmd render`, `fmd watch` and `fmd batch`,
/// so every surface renders a document the same way.
#[derive(Args, Clone)]
struct RenderStyleArgs {
    /// Publication palette: auto, light, dark, charcoal, high-contrast-light,
    /// or high-contrast-dark. Overrides the configured appearance.
    #[arg(long, value_name = "APPEARANCE")]
    appearance: Option<SystemAppearance>,
    /// Override one shared theme colour token as TOKEN=#HEX (e.g. accent=#0b5fff,
    /// fg=#102030, bg=#fbfaf7, code-bg=#f0f4f8). Repeatable. Applies to HTML, PDF,
    /// EPUB, and SVG from the same theme model.
    #[arg(long = "theme-color", value_name = "TOKEN=#HEX")]
    theme_colors: Vec<String>,
    /// Document title (defaults to the first heading).
    #[arg(long)]
    title: Option<String>,
    /// Document author metadata for HTML, PDF, and EPUB output.
    #[arg(long)]
    author: Option<String>,
    /// Document language tag for hyphenation and HTML lang attribute (e.g. "en", "de", "fr", "es", "nl").
    #[arg(long)]
    lang: Option<String>,
    /// Markdown dialect: "commonmark-gfm" leaves definition lists as text;
    /// "gfm-plus" supports extended syntax. Omission inherits native config.
    #[arg(long)]
    profile: Option<String>,
    /// Pass raw HTML in the source through instead of escaping it.
    #[arg(long)]
    allow_html: bool,
    /// Generate a table of contents.
    #[arg(long)]
    toc: bool,
    /// Maximum heading depth for table of contents (default: 3).
    #[arg(long)]
    toc_depth: Option<u8>,
    /// Font container format for embedded HTML font subsets: woff1 (default,
    /// ~half the bytes), woff2 (clean-room Brotli, ~65% smaller), or ttf (raw subset bytes).
    #[arg(long, value_enum)]
    html_font_format: Option<HtmlFontFormatArg>,
    /// HTML/EPUB font programs: subset (compact default) or full (preserve
    /// ligatures, kerning and mark positioning with larger embedded fonts).
    #[arg(long, value_enum)]
    font_embedding: Option<FontEmbeddingArg>,
    /// Typographic scale factor or preset for uniform type sizing across HTML and PDF.
    ///
    /// Accepts named presets (`xs`, `sm`, `compact`, `md`, `normal`, `default`, `lg`, `xl`, `2xl`, `huge`),
    /// percentages (e.g. `125%`), multipliers (e.g. `1.125`), or CSS sizes (`18px`, `12pt`).
    /// Scales body, headings, code, tables, and layout measure proportionally without aliasing.
    #[arg(long, value_name = "SCALE|PRESET", visible_alias = "type-size")]
    font_scale: Option<String>,
    /// PDF paper: letter, a4, a5, legal, tabloid, or WIDTHxHEIGHT in points.
    /// Custom dimensions retain their orientation. Requires --to pdf or both.
    #[arg(long, value_name = "SIZE")]
    page_size: Option<String>,
    /// PDF top margin in points. Omitted sides retain configured defaults.
    #[arg(long, value_name = "POINTS")]
    margin_top_pt: Option<f64>,
    /// PDF right margin in points.
    #[arg(long, value_name = "POINTS")]
    margin_right_pt: Option<f64>,
    /// PDF bottom margin in points.
    #[arg(long, value_name = "POINTS")]
    margin_bottom_pt: Option<f64>,
    /// PDF left margin in points.
    #[arg(long, value_name = "POINTS")]
    margin_left_pt: Option<f64>,
    /// Opt-in PDF body baseline grid in points (1..=144); 0 disables a configured grid.
    /// Incompatible with --fit-to-pages. Requires --to pdf or both.
    #[arg(long, value_name = "POINTS")]
    pdf_baseline_grid_pt: Option<f64>,
    /// Adaptive page budgeting solver to fit rendered PDF content into target pages.
    ///
    /// Automatically tunes micro-typographic scale (base font size, line height,
    /// and margins) via binary search to strictly fit the document in at most N pages.
    /// N must be positive and the target must be PDF or both. An unmet budget
    /// exits 70 before publishing output, with the achieved page count.
    #[arg(long, value_name = "PAGES", visible_alias = "target-pages")]
    fit_to_pages: Option<usize>,
    /// Opt-in microtypography for justified PDF body paragraphs (see
    /// docs/MICROTYPOGRAPHY.md). `protrusion` hangs punctuation into the
    /// margin (optical margin alignment) and also lets justified lines scale
    /// glyphs by up to 1.5%; `full` (alias `all`) names that combination
    /// explicitly. `protrusion-only` hangs punctuation without scaling glyphs;
    /// `expansion` scales glyphs without protrusion. Default `off` keeps
    /// output byte-identical to previous versions.
    #[arg(long, value_enum)]
    microtype: Option<MicrotypeArg>,
    /// Glyph-expansion budget for justified PDF lines, in per mille of the
    /// line width (0..=50). The modes that expand use 15 (1.5%); `0` turns
    /// expansion off, and a positive budget turns it on even with
    /// `--microtype off`.
    #[arg(long, value_name = "PERMILLE", value_parser = clap::value_parser!(u16).range(0..=50))]
    microtype_expansion: Option<u16>,
    /// Enable gradual adjacent demerits (Verna, DocEng '25) in the
    /// Knuth-Plass breaker for justified paragraphs: replaces the coarse
    /// 4-class fitness check with a penalty proportional to the spacing
    /// difference between consecutive lines, producing more homogeneous
    /// inter-word spacing. Default off — classic behavior.
    #[arg(long = "typography-homogeneous")]
    typography_homogeneous: bool,
    /// Enable river-seed demerits: penalize break candidates whose previous
    /// line's last inter-word space aligns horizontally with a space in the
    /// candidate line — breaking up vertical whitespace channels ("rivers").
    /// Works for justified and ragged text. Default off — classic behavior.
    #[arg(long = "typography-antiriver")]
    typography_antiriver: bool,
    /// Set PDF body paragraphs flush left with a ragged right edge instead
    /// of justified. The optimal line breaker keeps the rag even and still
    /// hyphenates; `--microtype` and `--typography-homogeneous` act only on
    /// justified lines and have no effect. Default off (justified); use
    /// =false to override config.
    #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pdf_ragged_right: Option<bool>,
    /// Typographic punctuation in static output formats: curly quotes and
    /// apostrophes, `--` as an en dash, `---` as an em dash and `...` as an
    /// ellipsis. Code, math, raw HTML prose, external URLs and image destinations
    /// are unchanged; resolved local fragments retain their original targets.
    /// Escapes and character references preserve literal punctuation. Unavailable with interactive
    /// HTML because edits cannot retain the transform. Use =false to override config.
    #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    smart_punctuation: Option<bool>,
    /// Multi-objective (Pareto) line breaking (Holkner): track bounded fronts
    /// of non-dominated break paths over structure and hyphenation demerits
    /// instead of a single scalar winner. Default off — byte-identical.
    #[arg(long = "typography-pareto")]
    typography_pareto: bool,
    /// Plass-style optimal pagination (Plass & Li, 1981): replace greedy
    /// per-page breaking with a document-wide DP minimizing total void
    /// badness plus keep-penalties. Better page fills under tight content;
    /// default off — greedy pagination.
    #[arg(long = "pdf-optimal-pagination")]
    pdf_optimal_pagination: bool,
    /// Require exact PDF page-boundary planning; fail instead of using fallback
    /// pagination. Implies optimal pagination. Use =false to override config.
    /// Requires --to pdf or both.
    #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pdf_strict_pagination: Option<bool>,
    /// Link PDF note numbers back to their first citation; accepts =false to
    /// override config. Requires --to pdf or both.
    #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pdf_footnote_backlinks: Option<bool>,
    /// Continue long text footnotes across PDF page feet. Supports optimal/strict
    /// pagination and baseline grids; default off; =false overrides config.
    #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pdf_split_footnotes: Option<bool>,
    #[command(flatten)]
    spacing: pdf_spacing::PdfSpacingArgs,
    /// Render muted line numbers in PDF fenced code blocks.
    #[arg(long)]
    pdf_line_numbers: bool,
    /// SVG poster width in points (144..=14400; default 612, US Letter).
    /// Supported by both ordinary rendering and --to svg batch jobs.
    #[arg(long = "svg-width-pt", value_name = "POINTS")]
    svg_width_pt: Option<f32>,
    #[command(flatten)]
    running: PdfRunningArgs,
    /// Base body font size override in points (clamped to [6, 24]).
    #[arg(long)]
    pdf_base_font_size: Option<f32>,
    /// Per-step heading geometric scale ratio (e.g. 1.25 for Major Third, clamped to [1.05, 2.0]).
    #[arg(long)]
    pdf_heading_scale: Option<f32>,
    /// H1 size as a multiple of the body size (clamped to [1, 4]; default
    /// about 2.18). Without --pdf-heading-scale, H2-H5 fall geometrically to
    /// body size; with it, each level divides by that ratio, never below body size.
    #[arg(long, value_name = "RATIO")]
    pdf_h1_scale: Option<f32>,
    /// Nominal table cell font size override in points (clamped to [5, base_font_size]).
    #[arg(long)]
    pdf_table_font_size: Option<f32>,
    /// Provide or override an image asset as DEST=PATH for HTML, PDF, SVG and
    /// EPUB, including stdin/--text input and PDF running header/footer images.
    /// DEST is an exact source destination; it need not have a file extension.
    /// File-based renders also auto-load relative local PNG/JPEG/GIF/SVG image
    /// destinations. HTML/SVG/EPUB retain GIF animation; PDF uses its first frame.
    /// PDF renders fetch remote http(s) destinations
    /// unless --no-remote-images is set; the render core itself never fetches
    /// or reads files.
    /// Repeat for multiple images.
    #[arg(long = "pdf-image", value_name = "DEST=PATH")]
    pdf_images: Vec<String>,
    /// Host TrueType or CFF1 OpenType face for a renderer slot as SLOT=PATH. Repeatable.
    /// SLOT is body-regular, body-bold, body-italic, body-bold-italic, or
    /// mono-regular. Applies to HTML, PDF, SVG and EPUB for consistent typography.
    /// Variable `wght` faces instance at the slot's pinned weight (see
    /// `--pdf-font-weight`); static faces ignore the pin. When body-bold is
    /// omitted and body-regular is a variable face, bold instances from that
    /// same file at weight 700.
    #[arg(long = "pdf-font", value_name = "SLOT=PATH")]
    pdf_fonts: Vec<String>,
    /// Select a zero-based face from a mapped TTC/OTC font collection.
    /// Bare INDEX selects body-regular; SLOT=INDEX selects another slot.
    /// Required for collections, omitted for standalone TTF/OTF fonts.
    #[arg(long = "pdf-font-face", value_name = "INDEX|SLOT=INDEX")]
    pdf_font_faces: Vec<String>,
    /// Pin CSS font-weight for a host font slot. Repeatable. Bare WEIGHT pins
    /// body-regular; SLOT=WEIGHT pins one slot. Range 1..=1000. Static faces
    /// ignore the pin (stderr warning `font_weight_ignored_static`).
    #[arg(long = "pdf-font-weight", value_name = "WEIGHT|SLOT=WEIGHT")]
    pdf_font_weights: Vec<String>,
    /// Maximum bytes accepted for each mapped/local image and each authorized
    /// remote image download. Applies to ordinary rendering and batch jobs.
    #[arg(long, default_value_t = DEFAULT_MAX_PDF_IMAGE_BYTES)]
    max_pdf_image_bytes: u64,
    /// Do not fetch remote http(s) image destinations for PDF/SVG output. By
    /// default render and batch download each hotlinked image (via system `curl`
    /// or `wget`, without their personal config files) with a timeout and the
    /// `--max-pdf-image-bytes` size cap so
    /// exported documents retain their images; a failed or disabled fetch degrades to the
    /// image's alt text with a warning. The render core itself never touches
    /// the network.
    #[arg(long)]
    no_remote_images: bool,
    /// Download and embed remote http(s) images in HTML/EPUB output, including
    /// batch jobs. Combined HTML/PDF output shares one fetched image snapshot.
    /// Uses the same timeout and byte cap as PDF/SVG downloads; explicit
    /// --pdf-image mappings take precedence. Ordinary HTML/EPUB stays offline
    /// unless this flag is supplied.
    #[arg(long, conflicts_with = "no_remote_images")]
    embed_remote_images: bool,
    /// Emit PDF/A-2b identification: XMP packet + sRGB OutputIntent. Spelling
    /// is `2b` (also `pdf-a-2b`). Default is off so historical PDF bytes stay
    /// identical. Library equivalent: `render_pdf_pdfa(..., PdfASettings::a2b())`.
    #[arg(long = "pdf-a", value_name = "PROFILE")]
    pdf_a: Option<String>,
    /// Fail closed on PDF/A-2b constructs this engine cannot carry (named
    /// `pdf_a_*` errors: `javascript:` / `file:` URI actions). Requires `--pdf-a 2b`.
    #[arg(long = "pdf-a-strict")]
    pdf_a_strict: bool,
    /// Per-image wall-clock timeout in seconds for authorized remote image fetches,
    /// including batch jobs. Zero uses the minimum one-second timeout.
    #[arg(long, default_value_t = DEFAULT_REMOTE_IMAGE_TIMEOUT_SECS)]
    remote_image_timeout_secs: u64,
}

#[derive(Args)]
struct RobotDocsArgs {
    #[command(subcommand)]
    command: Option<RobotDocsCommand>,
}

#[derive(Subcommand)]
enum RobotDocsCommand {
    /// Print the coding-agent quick guide.
    Guide,
}

#[derive(Args)]
struct DoctorArgs {
    /// Emit a stable JSON health report.
    #[arg(long)]
    json: bool,
    #[command(subcommand)]
    command: Option<DoctorCommand>,
}

#[derive(Subcommand)]
enum DoctorCommand {
    /// Audit Markdown corpus glyph coverage against bundled faces.
    Fonts(DoctorFontsArgs),
}

#[derive(Args)]
struct DoctorFontsArgs {
    /// Markdown file or directory to scan (recursed; no symlink follow).
    #[arg(long)]
    corpus: PathBuf,
    /// Emit the stable JSON schema on stdout.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct ConfigArgs {
    #[command(subcommand)]
    command: Option<ConfigCommand>,
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Show the resolved native config and equivalent theme.
    Show(ConfigShowArgs),
    /// Print the resolved value for one key.
    Get(ConfigGetArgs),
    /// Set one key in the native config file.
    Set(ConfigSetArgs),
    /// Print the native config path.
    Path(ConfigPathArgs),
}

#[derive(Args)]
struct ConfigShowArgs {
    /// Emit stable JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct ConfigGetArgs {
    /// Config key to read.
    key: String,
    /// Emit stable JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct ConfigSetArgs {
    /// Config key to write.
    key: String,
    /// Config value to write.
    value: String,
    /// Emit stable JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct ConfigPathArgs {
    /// Emit stable JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Copy, Clone, PartialEq, Eq, ValueEnum)]
enum Target {
    Html,
    Pdf,
    Both,
    /// EPUB 3 e-book (single file; a one-chapter book). Use --out - for stdout.
    Epub,
    /// Standalone vector SVG poster (glyphs as paths, zero fonts). Text format
    /// — streams to stdout like HTML when no --out is given.
    Svg,
    /// Self-hosting interactive HTML workspace with live editor, preview, and stats.
    #[value(
        name = "interactive-html",
        alias = "interactive",
        alias = "self-hosting"
    )]
    InteractiveHtml,
}

#[derive(Copy, Clone, ValueEnum)]
enum FontArg {
    Sans,
    Serif,
}

#[derive(Copy, Clone, ValueEnum)]
enum FontEmbeddingArg {
    Subset,
    Full,
}

impl From<FontEmbeddingArg> for crate::FontEmbedding {
    fn from(value: FontEmbeddingArg) -> Self {
        match value {
            FontEmbeddingArg::Subset => Self::Subset,
            FontEmbeddingArg::Full => Self::Full,
        }
    }
}

#[derive(Copy, Clone, ValueEnum)]
enum HtmlFontFormatArg {
    Ttf,
    Woff1,
    Woff2,
}

#[derive(Copy, Clone, Default, ValueEnum)]
enum RunningImagePositionArg {
    #[default]
    Left,
    Right,
}

impl From<RunningImagePositionArg> for crate::PdfRunningImagePosition {
    fn from(position: RunningImagePositionArg) -> Self {
        match position {
            RunningImagePositionArg::Left => Self::Left,
            RunningImagePositionArg::Right => Self::Right,
        }
    }
}

#[derive(Copy, Clone, Default, ValueEnum)]
enum MicrotypeArg {
    #[default]
    Off,
    /// Protrusion plus up to 1.5% glyph expansion (the same as `full`).
    Protrusion,
    /// Protrusion and glyph expansion together.
    #[value(alias = "all")]
    Full,
    /// Optical margin alignment with no glyph expansion.
    ProtrusionOnly,
    /// Glyph expansion only (Hàn Thế Thành): justified lines stretch/shrink
    /// word glyphs horizontally via the PDF `Tz` operator (±1.5%) instead of
    /// letter-spacing, keeping inter-word spaces closer to natural.
    Expansion,
}

impl From<HtmlFontFormatArg> for HtmlFontFormat {
    fn from(f: HtmlFontFormatArg) -> Self {
        match f {
            HtmlFontFormatArg::Ttf => HtmlFontFormat::Ttf,
            HtmlFontFormatArg::Woff1 => HtmlFontFormat::Woff1,
            HtmlFontFormatArg::Woff2 => HtmlFontFormat::Woff2,
        }
    }
}

impl From<MicrotypeArg> for crate::layout::MicrotypeOptions {
    fn from(m: MicrotypeArg) -> Self {
        match m {
            MicrotypeArg::Off => crate::layout::MicrotypeOptions::DISABLED,
            // CONSERVATIVE carries the 15 per-mille expansion budget; the
            // Tz emitter applies it as true glyph scaling on justified lines.
            MicrotypeArg::Protrusion | MicrotypeArg::Full => {
                crate::layout::MicrotypeOptions::CONSERVATIVE
            }
            MicrotypeArg::ProtrusionOnly => crate::layout::MicrotypeOptions::PROTRUSION_ONLY,
            MicrotypeArg::Expansion => crate::layout::MicrotypeOptions::EXPANSION_ONLY,
        }
    }
}

/// `--microtype` with an optional `--microtype-expansion` budget override.
fn microtype_options(
    mode: Option<MicrotypeArg>,
    expansion_per_mille: Option<u16>,
) -> crate::layout::MicrotypeOptions {
    let options: crate::layout::MicrotypeOptions = mode.unwrap_or_default().into();
    expansion_per_mille.map_or(options, |budget| options.with_expansion_per_mille(budget))
}

impl From<FontArg> for FontFamily {
    fn from(f: FontArg) -> Self {
        match f {
            FontArg::Sans => FontFamily::Sans,
            FontArg::Serif => FontFamily::Serif,
        }
    }
}

/// Entry point shared by `src/main.rs` and `src/bin/fmd.rs`.
#[must_use]
pub fn main() -> ExitCode {
    let cli = match Cli::try_parse_from(normalized_args()) {
        Ok(cli) => cli,
        Err(err) => return handle_parse_error(err),
    };
    let json = cli.json;

    let no_color = cli.no_color;
    let no_config = cli.no_config;
    if cli.robot_triage {
        return print_robot_triage();
    }
    match cli.command {
        Some(Command::Render(args)) => run_render(args, json, no_config),
        Some(Command::Capabilities) => print_capabilities(),
        Some(Command::RobotDocs(args)) => {
            let _guide = args.command.unwrap_or(RobotDocsCommand::Guide);
            print_robot_docs()
        }
        Some(Command::Doctor(args)) => run_doctor(args, json),
        Some(Command::Config(args)) => run_config(args, json, no_config),
        Some(Command::Stats(args)) => run_stats(args, json, no_config),
        Some(Command::Diff(args)) => run_diff(args, json, no_config),
        Some(Command::Book(args)) => crate::book::native::dispatch(args, json, no_config),
        #[cfg(feature = "batch")]
        Some(Command::Batch(args)) => run_batch(args, json, no_config),
        #[cfg(feature = "mcp")]
        Some(Command::Mcp(args)) => run_mcp(args),
        Some(Command::Verify(args)) => run_verify(args, json, no_color, no_config),
        Some(Command::Watch(args)) => run_watch(args, json, no_config),
        None => {
            let mut cmd = Cli::command();
            if cmd.print_long_help().is_err() {
                return fail(74, "writing help to stdout");
            }
            println!();
            ExitCode::SUCCESS
        }
    }
}

#[cfg(feature = "mcp")]
fn run_mcp(args: McpArgs) -> ExitCode {
    match crate::mcp::run_stdio_server(args.max_input_bytes) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(70, &format!("mcp server error: {e}")),
    }
}

fn watch_to_render(args: &WatchArgs) -> RenderArgs {
    RenderArgs {
        input: Some(args.input.display().to_string()),
        text: None,
        to: args.to,
        out: Some(args.out.clone()),
        font: args.font,
        css: args.css.clone(),
        search_index: None,
        interactive_html: false,
        max_input_bytes: DEFAULT_MAX_INPUT_BYTES,
        style: args.style.clone(),
        json: args.json,
    }
}

/// Capture preview HTML from the same parsed source, resolved options and
/// resources as the export. A failed render or publication never releases a
/// new preview, so editors retain their last successful document.
fn render_watched_file(
    args: &WatchArgs,
    json: bool,
    no_config: bool,
) -> (ExitCode, Option<String>) {
    let mut html = None;
    let status = run_render_with_preview(
        watch_to_render(args),
        json,
        no_config,
        args.serve.then_some(&mut html),
    );
    (status, html)
}

/// Host inputs shared by every watched document. The config path is retained
/// even before it exists; its current stylesheet is replaceable, unlike an
/// explicit --css/image/font mapping. An unreadable or invalid config retains
/// the last known stylesheet until a successful load establishes new ownership.
struct WatchPresentationInputs {
    fixed: Vec<PathBuf>,
    config: Option<PathBuf>,
    configured_css: Option<PathBuf>,
    inherit_css: bool,
    profile: Option<crate::Profile>,
    inherit_profile: bool,
}

impl WatchPresentationInputs {
    fn paths(&self) -> Vec<PathBuf> {
        self.fixed
            .iter()
            .chain(self.config.iter())
            .chain(self.configured_css.iter())
            .cloned()
            .collect()
    }

    fn contains(&self, path: &Path) -> bool {
        self.fixed.iter().any(|fixed| fixed == path)
            || self.config.as_deref() == Some(path)
            || self.configured_css.as_deref() == Some(path)
    }

    fn refresh(&mut self, events: &[crate::watch::ChangeEvent]) -> bool {
        if !self
            .config
            .as_ref()
            .is_some_and(|config| events.iter().any(|event| &event.path == config))
        {
            return false;
        }
        self.synchronize()
    }

    fn synchronize(&mut self) -> bool {
        let Some(path) = self.config.as_deref() else {
            return false;
        };
        // The ordinary renderer emits the load error and keeps the previous
        // export/preview. Do not discard useful dependency edges on that error.
        // Read the pinned config identity, with the same absent-file semantics
        // as FmdConfig::load_default, so watch ownership cannot change paths.
        let config = match std::fs::read_to_string(path) {
            Ok(source) => FmdConfig::parse(&source),
            Err(error) if error.kind() == IoErrorKind::NotFound => Ok(FmdConfig::default()),
            Err(_) => return false,
        };
        let Ok(config) = config else {
            return false;
        };
        let css_changed = self.inherit_css && config.custom_css != self.configured_css;
        let profile_changed = self.inherit_profile && config.render.profile != self.profile;
        if css_changed {
            self.configured_css = config.custom_css;
        }
        if profile_changed {
            self.profile = config.render.profile;
        }
        css_changed || profile_changed
    }
}

fn run_watch(args: WatchArgs, global_json: bool, no_config: bool) -> ExitCode {
    let json = global_json || args.json;
    let font_inputs = match parse_host_font_args(&args.style, json) {
        Ok(fonts) => fonts,
        Err(code) => return code,
    };
    let profile = match parse_profile_arg(&args.style, json) {
        Ok(profile) => profile,
        Err(code) => return code,
    };
    if let Err(code) = validate_running_image_target(&args.style, args.to, json) {
        return code;
    }
    if let Err(code) = parse_pdf_a_settings(&args.style, args.to, json) {
        return code;
    }
    if args.input.as_os_str() == "-" {
        return fail_json(
            64,
            "usage_error",
            "fmd watch needs a file path; stdin cannot be polled",
            json,
        );
    }
    if args.out.as_os_str() == "-" {
        return fail_json(
            64,
            "usage_error",
            "fmd watch requires a real --out path; stdout is not a watch sink",
            json,
        );
    }
    if args.measure == Some(0) {
        return fail_json(64, "usage_error", "--measure must be at least 1", json);
    }
    // Unlike a transient Markdown parse failure, invalid paper or margins
    // cannot be repaired by rebuilding the same source. Refuse them before
    // starting a polling loop that could never produce the requested output.
    let config = match load_config(no_config) {
        Ok(config) => config,
        Err(e) => return fail_json(66, "config_error", &format!("reading config: {e}"), json),
    };
    if let Err(code) = validate_interactive_smart_punctuation(
        args.style
            .smart_punctuation
            .or(config.render.smart_punctuation)
            .unwrap_or(false),
        args.to,
        false,
        json,
    ) {
        return code;
    }
    let profile = profile.or(config.render.profile);
    let mut page_theme = config.to_theme_with_appearance(args.style.appearance);
    if let Err(message) =
        page_theme.apply_color_overrides(args.style.theme_colors.iter().map(String::as_str))
    {
        return fail_json(64, "usage_error", &message, json);
    }
    if let Err(code) = apply_pdf_page_style(&args.style, args.to, &config, &mut page_theme, json) {
        return code;
    }
    let interval_ms = args.interval.max(1);
    let interval = Duration::from_millis(interval_ms);
    let mut extras = Vec::new();
    if let Some(css) = &args.css {
        extras.push(css.clone());
    }
    // Explicit mappings can point somewhere other than the source's image
    // destination (or supply a logo absent from Markdown). Watch every mapped
    // file so replacing the supplied bytes rebuilds all selected outputs.
    let logo_destinations = running_image_destinations(&args.style.running);
    for spec in &args.style.pdf_images {
        let (_, path) = match parse_pdf_image_spec(spec, &logo_destinations) {
            Ok(asset) => asset,
            Err(message) => return fail_json(64, "usage_error", &message, json),
        };
        extras.push(path);
    }
    // Custom faces are render inputs even when Markdown never mentions their
    // paths. Retain missing paths as well so installing a font repairs a failed
    // initial render without requiring a source edit.
    extras.extend(font_inputs.paths().map(Path::to_path_buf));
    let mut presentation = WatchPresentationInputs {
        fixed: extras,
        config: (!no_config).then(config_path),
        configured_css: args.css.is_none().then_some(config.custom_css).flatten(),
        inherit_css: args.css.is_none(),
        profile,
        inherit_profile: args.style.profile.is_none(),
    };
    // xjld: a directory input expands to every `*.md` file under it.
    // A directory with no `*.md` is a usage error (silent no-watch
    // would surprise agents that typed the wrong path).
    if args.input.is_dir() {
        let md_files = expand_md_directory(&args.input);
        if md_files.is_empty() {
            return fail_json(
                64,
                "usage_error",
                &format!(
                    "no *.md files found under {}; fmd watch <dir> requires at least one Markdown input",
                    args.input.display()
                ),
                json,
            );
        }
        return run_watch_directory(
            args,
            md_files,
            presentation,
            interval,
            json,
            no_config,
            profile,
        );
    }
    let paths = collect_watch_paths(&args.input, &presentation.paths());
    let debounce = if args.measure.is_some() {
        Duration::ZERO
    } else {
        interval
    };
    let mut watcher = PollWatcher::new_with_profile(paths, debounce, SystemClock, profile);
    // A config save between initial option admission and fingerprint priming
    // must not leave the initial render watching the previous stylesheet.
    // Retain the primed config fingerprint: a later save still emits an event.
    if presentation.synchronize() {
        watcher.set_profile(presentation.profile);
        watcher.replace_paths(collect_watch_paths(&args.input, &presentation.paths()));
    }
    let (_, initial_html) = render_watched_file(&args, json, no_config);
    let preview = if args.serve {
        match start_watch_preview() {
            Ok(preview) => Some(preview),
            Err(e) => {
                return fail_json(
                    70,
                    "preview_bind_failed",
                    &format!("loopback preview bind failed: {e}"),
                    json,
                );
            }
        }
    } else {
        None
    };
    if let (Some(preview), Some(html)) = (preview.as_ref(), initial_html) {
        refresh_watch_preview(preview, html);
    }
    report_watch_started(watcher.paths().len(), interval_ms, preview.as_ref(), json);
    if let Some(samples) = args.measure {
        return run_watch_measure(
            &args,
            json,
            no_config,
            samples,
            &mut watcher,
            &mut presentation,
            preview.as_ref(),
        );
    }
    loop {
        std::thread::sleep(interval);
        let events = watcher.poll();
        if events.is_empty() {
            continue;
        }
        if presentation.refresh(&events) {
            watcher.set_profile(presentation.profile);
            watcher.replace_paths(collect_watch_paths(&args.input, &presentation.paths()));
        }
        if json {
            let mut changed = String::from("[");
            for (i, event) in events.iter().enumerate() {
                if i > 0 {
                    changed.push(',');
                }
                changed.push('"');
                changed.push_str(&json_escape(&event.path.display().to_string()));
                changed.push('"');
            }
            changed.push(']');
            eprintln!(
                "{{\"ok\":true,\"event\":\"rebuild\",\"changed\":{changed},\"count\":{}}}",
                events.len()
            );
        } else if args.verbose {
            eprintln!(
                "fmd watch: {} change(s) across {} path(s); rebuilding",
                events.len(),
                watcher.paths().len()
            );
        } else {
            eprintln!(
                "fmd watch: {} changed; rebuilding",
                events[0].path.display()
            );
        }
        let (_, html) = render_watched_file(&args, json, no_config);
        if let (Some(preview), Some(html)) = (preview.as_ref(), html) {
            refresh_watch_preview(preview, html);
        }
    }
}

/// Render a complete directory tree, then rebuild every root affected by a
/// source, include, image or shared stylesheet change. Outputs retain paths
/// relative to the input directory, for both absolute and relative inputs.
fn run_watch_directory(
    args: WatchArgs,
    mut md_files: Vec<PathBuf>,
    mut presentation: WatchPresentationInputs,
    interval: Duration,
    json: bool,
    no_config: bool,
    profile: Option<crate::Profile>,
) -> ExitCode {
    if args.measure.is_some() {
        return fail_json(
            64,
            "usage_error",
            "--measure requires a single Markdown file, not a directory",
            json,
        );
    }
    if !args.out.is_dir() {
        return fail_json(
            64,
            "usage_error",
            "fmd watch <dir> requires --out to be a directory; the per-file output is written there",
            json,
        );
    }
    if let Err(error) = validate_watch_directory_outputs(&args, &md_files) {
        return fail_json(64, "usage_error", &error, json);
    }
    let paths = md_files
        .iter()
        .chain(&presentation.paths())
        .cloned()
        .collect();
    let mut watcher = PollWatcher::new_with_profile(paths, interval, SystemClock, profile);
    if presentation.synchronize() {
        watcher.set_profile(presentation.profile);
        watcher.replace_paths(
            md_files
                .iter()
                .chain(&presentation.paths())
                .cloned()
                .collect(),
        );
    }
    let protected = watch_directory_inputs(&watcher, no_config);
    for input in &md_files {
        if let Err(error) = validate_watch_directory_input(&args, input, &protected) {
            return fail_json(64, "usage_error", &error, json);
        }
    }
    let mut first_html = None;
    for input in &md_files {
        if let Some((_, html)) = render_watched_directory_file(&args, input, json, no_config)
            && first_html.is_none()
        {
            first_html = html;
        }
    }
    let preview = if args.serve {
        match start_watch_preview() {
            Ok(preview) => Some(preview),
            Err(e) => {
                return fail_json(
                    70,
                    "preview_bind_failed",
                    &format!("loopback preview bind failed: {e}"),
                    json,
                );
            }
        }
    } else {
        None
    };
    if let (Some(preview), Some(html)) = (preview.as_ref(), first_html) {
        refresh_watch_preview(preview, html);
    }
    report_watch_started(
        watcher.paths().len(),
        args.interval.max(1),
        preview.as_ref(),
        json,
    );
    let mut rebuild = std::collections::BTreeSet::new();
    let mut blocked = std::collections::BTreeSet::new();
    loop {
        std::thread::sleep(interval);
        let events = watcher.poll();
        if !events.is_empty() {
            // A dependency/source repair can release another document's
            // blocked output even when that document was not edited itself.
            rebuild.extend(blocked.iter().cloned());
        }
        for event in &events {
            let affected = watcher.affected_roots(&event.path);
            if presentation.contains(&event.path) || affected.is_empty() {
                rebuild.extend(md_files.iter().cloned());
            } else {
                rebuild.extend(affected);
            }
        }
        // Admit newly selected presentation inputs before checking any output
        // in the tree. A config change must not release source protection or
        // replace a stylesheet with another document's generated page.
        if presentation.refresh(&events) {
            watcher.set_profile(presentation.profile);
            watcher.replace_paths(
                md_files
                    .iter()
                    .chain(&presentation.paths())
                    .cloned()
                    .collect(),
            );
        }
        let discovered = expand_md_directory(&args.input);
        if discovered != md_files {
            if let Err(error) = validate_watch_directory_outputs(&args, &discovered) {
                return fail_json(64, "usage_error", &error, json);
            }
            rebuild.extend(blocked.iter().cloned());
            for input in &discovered {
                if !md_files.contains(input) {
                    rebuild.insert(input.clone());
                }
            }
            for removed in &md_files {
                if !discovered.contains(removed) {
                    if json {
                        eprintln!(
                            "{{\"ok\":true,\"event\":\"watch_source_removed\",\"path\":\"{}\",\"output_retained\":true}}",
                            json_escape(&removed.display().to_string())
                        );
                    } else {
                        eprintln!(
                            "fmd watch: source removed {}; retaining its previous output",
                            removed.display()
                        );
                    }
                }
            }
            md_files = discovered;
            watcher.replace_paths(
                md_files
                    .iter()
                    .chain(&presentation.paths())
                    .cloned()
                    .collect(),
            );
            blocked.retain(|input| md_files.contains(input));
        }
        // A settling source intentionally retains its old dependency graph.
        // Keep queued rebuilds until all pending saves have settled so a
        // newly introduced image/include cannot be overwritten using old edges.
        if watcher.pending_len() != 0 || rebuild.is_empty() {
            continue;
        }
        let protected = watch_directory_inputs(&watcher, no_config);
        for input in std::mem::take(&mut rebuild) {
            if !md_files.contains(&input) {
                continue;
            }
            if let Err(error) = validate_watch_directory_input(&args, &input, &protected) {
                let _ = fail_json(64, "usage_error", &error, json);
                blocked.insert(input);
                continue;
            }
            blocked.remove(&input);
            if let Some((per_file, html)) =
                render_watched_directory_file(&args, &input, json, no_config)
            {
                if let (Some(preview), Some(html)) = (preview.as_ref(), html) {
                    refresh_watch_preview(preview, html);
                }
                if json {
                    eprintln!(
                        "{{\"ok\":true,\"event\":\"watched_rebuild\",\"path\":\"{}\",\"out\":\"{}\"}}",
                        json_escape(&input.display().to_string()),
                        json_escape(&per_file.out.display().to_string())
                    );
                } else if args.verbose {
                    eprintln!(
                        "fmd: re-rendered {} -> {} ({} files watched)",
                        input.display(),
                        per_file.out.display(),
                        md_files.len()
                    );
                } else {
                    eprintln!("fmd: re-rendered {}", input.display());
                }
            }
        }
    }
}

fn watch_directory_args(args: &WatchArgs, input: &Path) -> Result<WatchArgs, String> {
    let relative = input.strip_prefix(&args.input).map_err(|_| {
        format!(
            "watch input {} is outside {}",
            input.display(),
            args.input.display()
        )
    })?;
    let extension = match args.to {
        Target::Html | Target::Both | Target::InteractiveHtml => "html",
        Target::Pdf => "pdf",
        Target::Epub => "epub",
        Target::Svg => "svg",
    };
    Ok(WatchArgs {
        input: input.to_path_buf(),
        out: args.out.join(relative.with_extension(extension)),
        ..args.clone()
    })
}

fn validate_watch_directory_outputs(args: &WatchArgs, inputs: &[PathBuf]) -> Result<(), String> {
    let mut destinations = protected_paths::ProtectedInputs::default();
    let mut owners = std::collections::BTreeMap::new();
    for input in inputs {
        for output in watch_directory_outputs(args, input)? {
            if let Some(previous_output) = destinations.source_for(&output) {
                let previous = owners
                    .get(previous_output)
                    .copied()
                    .unwrap_or(previous_output);
                return Err(format!(
                    "{} and {} map to the same output {}; rename one source before watching",
                    previous.display(),
                    input.display(),
                    output.display()
                ));
            }
            destinations.insert(&output);
            owners.insert(output, input.as_path());
        }
    }
    Ok(())
}

fn watch_directory_outputs(args: &WatchArgs, input: &Path) -> Result<Vec<PathBuf>, String> {
    let per_file = watch_directory_args(args, input)?;
    Ok(if matches!(args.to, Target::Both) {
        vec![per_file.out.clone(), per_file.out.with_extension("pdf")]
    } else {
        vec![per_file.out]
    })
}

fn watch_directory_inputs(
    watcher: &PollWatcher<SystemClock>,
    no_config: bool,
) -> protected_paths::ProtectedInputs {
    let mut protected = protected_paths::ProtectedInputs::default();
    for path in watcher.input_paths() {
        protected.insert(path);
    }
    if !no_config {
        protected.insert(&config_path());
    }
    protected
}

fn validate_watch_directory_input(
    args: &WatchArgs,
    input: &Path,
    protected: &protected_paths::ProtectedInputs,
) -> Result<(), String> {
    for output in watch_directory_outputs(args, input)? {
        if let Some(source) = protected.source_for(&output) {
            return Err(format!(
                "refusing to overwrite watched input {} with output {}; choose a distinct output directory or remove the conflicting reference",
                source.display(),
                output.display()
            ));
        }
    }
    Ok(())
}

fn render_watched_directory_file(
    args: &WatchArgs,
    input: &Path,
    json: bool,
    no_config: bool,
) -> Option<(WatchArgs, Option<String>)> {
    let per_file = match watch_directory_args(args, input) {
        Ok(args) => args,
        Err(error) => {
            let _ = fail_json(64, "usage_error", &error, json);
            return None;
        }
    };
    if let Some(parent) = per_file.out.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        let _ = fail_json(
            73,
            "output_error",
            &format!("creating {}: {error}", parent.display()),
            json,
        );
        return None;
    }
    let (status, html) = render_watched_file(&per_file, json, no_config);
    (status == ExitCode::SUCCESS).then_some((per_file, html))
}

fn report_watch_started(
    path_count: usize,
    interval_ms: u64,
    preview: Option<&WatchPreview>,
    json: bool,
) {
    if json {
        eprint!(
            "{{\"ok\":true,\"event\":\"watching\",\"paths\":{path_count},\"interval_ms\":{interval_ms}"
        );
        if let Some(preview) = preview {
            eprint!(",\"preview\":\"http://127.0.0.1:{}/\"", preview.port);
        }
        eprintln!("}}");
    } else {
        eprint!("fmd watch: {path_count} path(s), interval {interval_ms}ms");
        if let Some(preview) = preview {
            eprint!("; preview http://127.0.0.1:{}/", preview.port);
        }
        eprintln!("; Ctrl-C to stop");
    }
}

#[cfg(debug_assertions)]
const WATCH_MEASURE_BUDGET_MS: f64 = 500.0;
#[cfg(not(debug_assertions))]
const WATCH_MEASURE_BUDGET_MS: f64 = 150.0;

fn run_watch_measure(
    args: &WatchArgs,
    json: bool,
    no_config: bool,
    samples: u32,
    watcher: &mut PollWatcher<SystemClock>,
    presentation: &mut WatchPresentationInputs,
    preview: Option<&WatchPreview>,
) -> ExitCode {
    let mut totals = Vec::with_capacity(samples as usize);
    for n in 1..=samples {
        if let Err(e) = append_watch_measure_marker(&args.input, n) {
            return fail_json(
                66,
                "input_error",
                &format!("writing measure marker: {e}"),
                json,
            );
        }
        let t0 = Instant::now();
        let detect = match wait_for_watch_change(watcher, Duration::from_secs(5)) {
            Some(elapsed) => elapsed,
            None => {
                return fail_json(
                    70,
                    "measure_timeout",
                    &format!("sample {n}: no change detected within 5s"),
                    json,
                );
            }
        };
        if presentation.synchronize() {
            watcher.set_profile(presentation.profile);
            watcher.replace_paths(collect_watch_paths(&args.input, &presentation.paths()));
        }
        let t_render = Instant::now();
        let mut html = None;
        let status = run_render_with_preview(
            watch_to_render_quiet(args),
            false,
            no_config,
            preview.map(|_| &mut html),
        );
        if status != ExitCode::SUCCESS {
            return status;
        }
        let render_ms = t_render.elapsed().as_secs_f64() * 1000.0;
        let t_serve = Instant::now();
        if let (Some(preview), Some(html)) = (preview, html) {
            refresh_watch_preview(preview, html);
        }
        let serve_ms = t_serve.elapsed().as_secs_f64() * 1000.0;
        let total_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let detect_ms = detect.as_secs_f64() * 1000.0;
        totals.push(total_ms);
        eprintln!(
            "{{\"ok\":true,\"event\":\"sample\",\"n\":{n},\"detect_ms\":{},\"render_ms\":{},\"serve_ms\":{},\"total_ms\":{}}}",
            json_num(detect_ms),
            json_num(render_ms),
            json_num(serve_ms),
            json_num(total_ms)
        );
    }
    let p95 = percentile(&totals, 0.95);
    let pass = p95 <= WATCH_MEASURE_BUDGET_MS;
    eprintln!(
        "{{\"ok\":{},\"event\":\"measure\",\"samples\":{samples},\"p95_ms\":{},\"budget_ms\":{},\"verdict\":\"{}\"}}",
        if pass { "true" } else { "false" },
        json_num(p95),
        json_num(WATCH_MEASURE_BUDGET_MS),
        if pass { "pass" } else { "fail" }
    );
    if pass {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn watch_to_render_quiet(args: &WatchArgs) -> RenderArgs {
    let mut render = watch_to_render(args);
    render.json = false;
    render
}

fn append_watch_measure_marker(path: &Path, n: u32) -> std::io::Result<()> {
    use std::fs::OpenOptions;
    let mut file = OpenOptions::new().append(true).open(path)?;
    writeln!(file, "\n<!-- fmd-watch-measure-{n} -->")?;
    file.flush()
}

fn wait_for_watch_change(
    watcher: &mut PollWatcher<SystemClock>,
    timeout: Duration,
) -> Option<Duration> {
    let start = Instant::now();
    loop {
        let events = watcher.poll();
        if !events.is_empty() {
            return Some(start.elapsed());
        }
        if start.elapsed() >= timeout {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn percentile(samples: &[f64], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let rank = (p * sorted.len() as f64).ceil() as usize;
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

fn json_num(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let mut s = format!("{value:.3}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s.is_empty() { "0".to_string() } else { s }
}

struct WatchPreview {
    port: u16,
    html: Arc<Mutex<String>>,
    clients: Arc<Mutex<Vec<TcpStream>>>,
}

fn start_watch_preview() -> std::io::Result<WatchPreview> {
    let (listener, port) = bind_loopback()?;
    let html = Arc::new(Mutex::new(String::new()));
    let clients = Arc::new(Mutex::new(Vec::new()));
    let html_for_thread = Arc::clone(&html);
    let clients_for_thread = Arc::clone(&clients);
    std::thread::Builder::new()
        .name("fmd-watch-preview".to_string())
        .spawn(move || preview_accept_loop(listener, html_for_thread, clients_for_thread))?;
    Ok(WatchPreview {
        port,
        html,
        clients,
    })
}

fn refresh_watch_preview(preview: &WatchPreview, html: String) {
    {
        let mut slot = preview.html.lock().unwrap_or_else(|e| e.into_inner());
        *slot = html;
    }
    retain_watch_clients(&preview.clients, |stream| {
        stream
            .write_all(sse_reload_event().as_bytes())
            .and_then(|()| stream.flush())
            .is_ok()
    });
}

fn retain_watch_clients<T>(clients: &Mutex<Vec<T>>, mut keep: impl FnMut(&mut T) -> bool) {
    // SAFETY: detach the current generation before invoking caller-controlled or blocking work.
    // The accept loop can therefore register new clients while a slow socket is timing out, and
    // concurrent broadcasts cannot retain this registry mutex across external I/O.
    let mut detached = {
        let mut registered = clients.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *registered)
    };
    detached.retain_mut(&mut keep);
    clients
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .append(&mut detached);
}

fn preview_accept_loop(
    listener: TcpListener,
    html: Arc<Mutex<String>>,
    clients: Arc<Mutex<Vec<TcpStream>>>,
) {
    for incoming in listener.incoming() {
        let Ok(mut stream) = incoming else {
            continue;
        };
        let _ = stream.set_nodelay(true);
        let head = read_http_head(&mut stream);
        match route_for(&head) {
            Route::Index => {
                let body = html.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let bytes = render_response(Route::Index, &body, "");
                let _ = stream.write_all(&bytes);
            }
            Route::Events => {
                let bytes = render_response(Route::Events, "", &sse_preamble());
                if stream
                    .write_all(&bytes)
                    .and_then(|()| stream.flush())
                    .is_ok()
                {
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    clients
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(stream);
                }
            }
            Route::NotFound => {
                let bytes = render_response(Route::NotFound, "", "");
                let _ = stream.write_all(&bytes);
            }
        }
    }
}

fn read_http_head(stream: &mut TcpStream) -> Vec<u8> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 512];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n")
                    || buf.windows(2).any(|w| w == b"\n\n")
                    || buf.len() >= 8192
                {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    buf
}

fn run_render(args: RenderArgs, global_json: bool, no_config: bool) -> ExitCode {
    run_render_with_preview(args, global_json, no_config, None)
}

fn validate_interactive_smart_punctuation(
    smart_punctuation: bool,
    target: Target,
    interactive_html: bool,
    json: bool,
) -> Result<(), ExitCode> {
    if smart_punctuation && (interactive_html || matches!(target, Target::InteractiveHtml)) {
        return Err(fail_json(
            64,
            "unsupported_target_option",
            "--smart-punctuation cannot be used with interactive HTML: the editing runtime cannot retain it; use --to html without --interactive-html for a static document, or pass --smart-punctuation=false for an editable workspace, overriding config",
            json,
        ));
    }
    Ok(())
}

fn run_render_with_preview(
    mut args: RenderArgs,
    global_json: bool,
    no_config: bool,
    preview_html: Option<&mut Option<String>>,
) -> ExitCode {
    let json = global_json || args.json;
    let want_preview = preview_html.is_some();
    let font_inputs = match parse_host_font_args(&args.style, json) {
        Ok(fonts) => fonts,
        Err(code) => return code,
    };
    if let Err(code) = validate_running_image_target(&args.style, args.to, json) {
        return code;
    }
    let pdf_a = match parse_pdf_a_settings(&args.style, args.to, json) {
        Ok(settings) => settings,
        Err(code) => return code,
    };
    if out_is_stdout(&args)
        && (matches!(args.to, Target::Both)
            || (args.interactive_html
                && !matches!(args.to, Target::Html | Target::InteractiveHtml)))
    {
        return fail_json(
            64,
            "usage_error",
            "`--out -` writes one document to stdout; --to both and interactive HTML combined with another format require a real output path",
            json,
        );
    }
    let config = match load_config(no_config) {
        Ok(config) => config,
        Err(e) => return fail_json(66, "config_error", &format!("reading config: {e}"), json),
    };
    // lang/toc/toc_depth merge below frontmatter, so they wait for it.
    apply_config_render_defaults(&mut args.style, &config.render);
    if let Err(code) = validate_interactive_smart_punctuation(
        args.style.smart_punctuation.unwrap_or(false),
        args.to,
        args.interactive_html,
        json,
    ) {
        return code;
    }
    // Source grammar also controls include protection and resource rebasing;
    // selecting it after expansion or AST parsing loses that ownership.
    let profile = match parse_profile_arg(&args.style, json) {
        Ok(profile) => profile,
        Err(code) => return code,
    };

    let mut input_paths = Vec::new();
    if !no_config {
        input_paths.push(config_path());
    }

    let mut theme = config.to_theme_with_appearance(args.style.appearance);
    if let Err(message) =
        theme.apply_color_overrides(args.style.theme_colors.iter().map(String::as_str))
    {
        return fail_json(64, "usage_error", &message, json);
    }
    if let Some(font) = args.font {
        theme = theme.with_font(font.into());
    }

    let font_scale = match parse_font_scale_arg(&args.style, json) {
        Ok(scale) => scale,
        Err(code) => return code,
    };

    if let Some(scale) = font_scale {
        theme = theme.with_font_scale(scale);
    }

    let pdf_spacing = match apply_pdf_page_style(&args.style, args.to, &config, &mut theme, json) {
        Ok(enabled) => enabled,
        Err(code) => return code,
    };

    let src = match read_input(
        args.input.as_deref(),
        args.text.as_deref(),
        args.max_input_bytes,
    ) {
        Ok(s) => s,
        Err(e) => return fail_json(66, "input_error", &format!("reading input: {e}"), json),
    };

    // Transclusion (qpqv): expand {{#include path}} for FILE inputs before
    // parsing. The resolver sandboxes to the top input's directory and
    // resolves each include relative to the INCLUDING file. stdin/--text have
    // no base directory: a directive there is a usage error, never a silent
    // skip.
    let src = if crate::transclude::has_includes(&src) {
        match args.input.as_deref() {
            Some("-") | None => {
                let budget = usize::try_from(args.max_input_bytes)
                    .unwrap_or(usize::MAX)
                    .min(crate::transclude::DEFAULT_MAX_EXPANDED_BYTES);
                match crate::transclude::expand_includes_with_limit_and_profile(
                    &src,
                    &|_, _| {
                        Err(
                            "{{#include}} needs a file input (stdin/--text have no base directory)"
                                .to_owned(),
                        )
                    },
                    budget,
                    profile,
                ) {
                    Ok(expanded) => expanded,
                    Err(error) => return fail_json(64, "usage_error", &error.to_string(), json),
                }
            }
            Some(input_path) => {
                let expansion = crate::watch::expand_file_includes_with_profile(
                    &src,
                    Path::new(input_path),
                    args.max_input_bytes,
                    profile,
                );
                input_paths.extend(expansion.input_paths().map(Path::to_path_buf));
                match expansion.result {
                    Ok(expanded) => expanded,
                    Err(e) => return fail_json(66, "input_error", &e, json),
                }
            }
        }
    } else {
        src
    };

    let css_path = args.css.clone().or_else(|| config.custom_css.clone());
    let custom_css = match css_path.as_deref() {
        Some(p) => match read_stylesheet(p) {
            Ok(s) => {
                input_paths.push(p.to_path_buf());
                Some(s)
            }
            Err(e) => {
                return fail_json(
                    66,
                    "input_error",
                    &format!("reading stylesheet {}: {e}", p.display()),
                    json,
                );
            }
        },
        None => None,
    };

    let want_html = matches!(
        args.to,
        Target::Html | Target::Both | Target::InteractiveHtml
    ) || args.interactive_html;
    let want_pdf = matches!(args.to, Target::Pdf | Target::Both);
    let want_epub = matches!(args.to, Target::Epub);
    let want_svg = matches!(args.to, Target::Svg);
    // The interactive companion is a real second output, just like --to both.
    // Give every artifact its own extension and keep combined publications off
    // stdout even when --out is omitted (HTML plus SVG would otherwise mix).
    let single = !(want_html && (want_pdf || want_epub || want_svg));

    // Refuse to overwrite the input file. `read_input` already slurped the
    // source into memory, so writing an output onto the same path would
    // silently destroy the user's Markdown (e.g. `fmd README.md --out
    // README.md`, `fmd notes.md --to pdf --out notes.md`, or a `.md` file
    // misnamed `doc.pdf` rendered with `--to pdf`). Check every file target
    // before writing any of them so we fail fast with nothing written.
    // Derive every actual destination once, including optional sidecars. Keep
    // stdout out of this list; all file-producing formats use the same guard.
    let html_path = want_html.then(|| out_path(&args, single, "html")).flatten();
    let pdf_path = want_pdf.then(|| out_path(&args, single, "pdf")).flatten();
    let epub_path = want_epub.then(|| out_path(&args, single, "epub")).flatten();
    let svg_path = want_svg
        .then(|| out_path(&args, single, "svg"))
        .flatten()
        .filter(|path| !is_stdout_path(path));
    let file_targets: Vec<PathBuf> = html_path
        .iter()
        .chain(&pdf_path)
        .chain(&epub_path)
        .chain(&svg_path)
        .chain(&args.search_index)
        .cloned()
        .collect();
    if let Some(clash) = find_input_overwrite(args.input.as_deref(), &file_targets) {
        return fail_json(
            64,
            "usage_error",
            &format!(
                "refusing to overwrite the input file {} with rendered output; write to a different --out or --search-index path",
                clash.display()
            ),
            json,
        );
    }

    let pdf_metadata_epoch = if want_pdf {
        match source_date_epoch() {
            Ok(epoch) => epoch,
            Err(e) => return fail_json(64, "usage_error", &e, json),
        }
    } else {
        None
    };
    let font_assets = match font_inputs.load(&mut input_paths) {
        Ok(assets) => assets,
        Err(HostFontError::Usage(e)) => return fail_json(64, "usage_error", &e, json),
        Err(HostFontError::Input(e)) => return fail_json(66, "input_error", &e, json),
    };
    if json {
        report_font_assets(&font_assets);
    }
    // Frontmatter metadata (qqst): the parser skips a leading --- key=value
    // block; harvest it here so document metadata flows into HTML <title> /
    // PDF metadata / hyphenation language / TOC. Precedence: explicit CLI flag
    // > frontmatter > first-heading default (unchanged when absent).
    let frontmatter = crate::parse::split_frontmatter(&src).0;
    let frontmatter_unknown = frontmatter
        .as_ref()
        .map(|fm| fm.unknown_keys.clone())
        .unwrap_or_default();
    for key in &frontmatter_unknown {
        eprintln!(
            "fmd: warning: unknown frontmatter key \"{key}\" (supported: title, author, lang, toc, toc_depth)"
        );
    }
    let frontmatter_title = frontmatter.as_ref().and_then(|fm| fm.title.clone());
    let frontmatter_author = frontmatter.as_ref().and_then(|fm| fm.author.clone());
    // Precedence: flag, then frontmatter, then native config.
    let frontmatter_lang = frontmatter
        .as_ref()
        .and_then(|fm| fm.lang.clone())
        .or_else(|| config.render.lang.clone());
    let frontmatter_toc = frontmatter
        .as_ref()
        .and_then(|fm| fm.toc)
        .or(config.render.toc);
    let frontmatter_toc_depth = frontmatter
        .as_ref()
        .and_then(|fm| fm.toc_depth)
        .or(config.render.toc_depth);
    let smart_punctuation = args.style.smart_punctuation.unwrap_or(false);
    let doc = if smart_punctuation {
        crate::parse::parse_with_smart_punctuation(&src, profile)
    } else {
        crate::parse_markdown_with_profile(&src, profile)
    };
    let mut image_destinations = Vec::new();
    let lowered_doc = crate::safe_html::lower(&doc);
    collect_image_destinations(&lowered_doc.blocks, &mut image_destinations);
    // Explicit logo keys also disambiguate DEST=PATH mappings whose key
    // contains '='. Keep them out of Markdown's automatic/remote loading.
    let mut explicit_image_destinations = image_destinations.clone();
    explicit_image_destinations.extend(running_image_destinations(&args.style.running));
    let base_image_dir = auto_pdf_image_base_dir(args.input.as_deref(), args.text.as_deref());
    // Every admitted local image path remains source material, even when it
    // is missing, a dangling alias, or superseded by explicitly supplied bytes.
    // Publishing there would change what the next render reads from the source.
    if let Some(base_dir) = base_image_dir.as_deref() {
        input_paths.extend(
            image_destinations
                .iter()
                .filter_map(|destination| auto_pdf_image_path(destination.trim(), base_dir)),
        );
    }
    // Read the explicitly supplied bytes once, regardless of output format.
    // In combined output both renderers must see the same override, even if
    // the source also names a different automatically discoverable local file.
    let mut publication_image_assets = match read_pdf_image_assets_recording(
        &args.style.pdf_images,
        args.style.max_pdf_image_bytes,
        &explicit_image_destinations,
        &mut input_paths,
    ) {
        Ok(assets) => assets,
        Err(PdfImageError::Usage(e)) => return fail_json(64, "usage_error", &e, json),
        Err(PdfImageError::Input(e)) => return fail_json(66, "input_error", &e, json),
    };
    // Resolve each local asset once. When remote embedding is requested,
    // every output receives the same bytes even if the source changes during
    // rendering. Without it, HTML keeps the historical hotlink policy.
    if let Some(base_dir) = base_image_dir.as_deref()
        && let Err(e) = append_auto_image_assets_recording(
            &doc,
            base_dir,
            &mut publication_image_assets,
            args.style.max_pdf_image_bytes,
            if want_epub {
                "EPUB"
            } else if want_html {
                "HTML"
            } else {
                "PDF"
            },
            &mut input_paths,
        )
    {
        return fail_json(66, "input_error", &e, json);
    }
    let mut html_image_assets =
        if (want_html || want_epub) && (want_pdf || want_svg) && !args.style.embed_remote_images {
            publication_image_assets.clone()
        } else {
            Vec::new()
        };
    if !args.style.no_remote_images && (want_pdf || want_svg || args.style.embed_remote_images) {
        append_remote_image_assets(
            &image_destinations,
            &mut publication_image_assets,
            args.style.max_pdf_image_bytes,
            args.style.remote_image_timeout_secs,
            json,
        );
    }
    // SVG posters draw the same host image bytes as PDF.
    let mut pdf_image_assets = if want_pdf || want_svg {
        if (args.style.embed_remote_images && (want_html || want_epub))
            || (want_preview && !want_html)
        {
            html_image_assets.clone_from(&publication_image_assets);
        }
        publication_image_assets
    } else {
        html_image_assets = publication_image_assets;
        Vec::new()
    };

    // Includes and presentation resources are source material too. Protect
    // existing files, missing paths, and both entries and targets of aliases
    // before any renderer or writer can replace them.
    let mut protected = protected_paths::ProtectedInputs::default();
    for input in &input_paths {
        protected.insert(input);
    }
    for output in &file_targets {
        if let Some(input) = protected.source_for(output) {
            return fail_json(
                64,
                "usage_error",
                &format!(
                    "refusing to overwrite render input {} with output {}; write to a different --out or --search-index path",
                    input.display(),
                    output.display(),
                ),
                json,
            );
        }
    }

    // `--to both` run whose PDF render fails never leaves a stale HTML file on
    // disk (previously HTML was written, then a PDF failure returned exit 70
    // with the HTML already committed).
    let mut streamed_html_options = None;
    let html_render = if want_html || want_preview {
        let opts = HtmlOptions {
            theme: theme.clone(),
            title: args
                .style
                .title
                .clone()
                .or_else(|| frontmatter_title.clone()),
            author: args
                .style
                .author
                .clone()
                .or_else(|| frontmatter_author.clone()),
            custom_css: custom_css.clone(),
            allow_raw_html: args.style.allow_html,
            font_assets: font_assets.clone(),
            image_assets: html_image_assets.clone(),
            lang: args.style.lang.clone().or_else(|| frontmatter_lang.clone()),
            profile,
            toc: args.style.toc || frontmatter_toc.unwrap_or(false),
            toc_depth: args.style.toc_depth.or(frontmatter_toc_depth),
            html_font_format: args
                .style
                .html_font_format
                .map(HtmlFontFormat::from)
                .unwrap_or_default(),
            font_embedding: args
                .style
                .font_embedding
                .map(crate::FontEmbedding::from)
                .unwrap_or_default(),
        };
        let is_interactive = args.interactive_html || matches!(args.to, Target::InteractiveHtml);
        if is_interactive {
            match crate::interactive::render_interactive_html_checked(&doc, &src, &opts) {
                Ok(html) => Some(html),
                Err(error) => return fail_render(error, json),
            }
        } else if !want_preview {
            if let Err(error) = opts
                .font_assets
                .validate()
                .and_then(|()| crate::html::validate_font_usage(&doc, &opts))
            {
                return fail_render(error, json);
            }
            streamed_html_options = Some(opts);
            None
        } else {
            match render_html_document(&doc, &opts) {
                Ok(html) => Some(html),
                Err(e) => return fail_render(e, json),
            }
        }
    } else {
        None
    };

    // Preview-only HTML is not an export or stdout payload. Keep it until
    // every requested output has rendered and published successfully.
    let html_bytes = if want_html {
        html_render.as_deref().map(str::as_bytes)
    } else {
        None
    };

    let pdf_render = if want_pdf {
        let mut pdf_theme = theme.clone();
        pdf_spacing.apply(&mut pdf_theme.spacing);
        let opts = PdfOptions {
            theme: pdf_theme,
            title: args
                .style
                .title
                .clone()
                .or_else(|| frontmatter_title.clone()),
            author: args
                .style
                .author
                .clone()
                .or_else(|| frontmatter_author.clone()),
            lang: args.style.lang.clone().or_else(|| frontmatter_lang.clone()),
            profile,
            metadata_epoch_seconds: pdf_metadata_epoch,
            allow_raw_html: args.style.allow_html,
            code_line_numbers: args.style.pdf_line_numbers,
            page_numbers: args.style.running.pdf_page_numbers,
            footnote_backlinks: args
                .style
                .pdf_footnote_backlinks
                .or(config.render.pdf_footnote_backlinks)
                .unwrap_or(false),
            split_footnotes: args
                .style
                .pdf_split_footnotes
                .or(config.render.pdf_split_footnotes)
                .unwrap_or(false),
            use_theme_spacing: pdf_spacing.enabled,
            running: pdf_running_content(&args.style.running),
            base_font_size: args
                .style
                .pdf_base_font_size
                .or_else(|| font_scale.map(|s| s.pdf_base_pt())),
            heading_scale: args.style.pdf_heading_scale,
            h1_scale: args.style.pdf_h1_scale,
            table_font_size: args.style.pdf_table_font_size,
            // PDF and SVG targets are exclusive, so PDF may own the bytes.
            image_assets: std::mem::take(&mut pdf_image_assets),
            font_assets: font_assets.clone(),
            toc: args.style.toc || frontmatter_toc.unwrap_or(false),
            toc_depth: args.style.toc_depth.or(frontmatter_toc_depth),
            fit_to_pages: args.style.fit_to_pages,
            microtype: microtype_options(args.style.microtype, args.style.microtype_expansion),
            gradual_demerits: args.style.typography_homogeneous,
            river_penalty: args.style.typography_antiriver,
            ragged_right: args.style.pdf_ragged_right.unwrap_or(false),
            pareto_line_breaking: args.style.typography_pareto,
            optimal_pagination: args.style.pdf_optimal_pagination,
            strict_pagination: args
                .style
                .pdf_strict_pagination
                .or(config.render.pdf_strict_pagination)
                .unwrap_or(false),
        };
        match render_pdf_with_pdfa(&doc, &opts, pdf_a, json) {
            // Keep render errors typed with a distinct exit code (70 = render
            // failure/unavailable subsystem) as richer PDF validation lands.
            Ok(rendered) => Some((rendered.warnings, rendered.bytes)),
            Err(code) => return code,
        }
    } else {
        None
    };

    // EPUB: one-chapter book from the same AST (bead 28t8). Finish the binary
    // archive before publishing it to a staged file or explicitly chosen stdout.
    let epub_render = if want_epub {
        let opts = HtmlOptions {
            theme: theme.clone(),
            title: args
                .style
                .title
                .clone()
                .or_else(|| frontmatter_title.clone()),
            author: args
                .style
                .author
                .clone()
                .or_else(|| frontmatter_author.clone()),
            custom_css,
            allow_raw_html: args.style.allow_html,
            font_assets: font_assets.clone(),
            image_assets: html_image_assets,
            lang: args.style.lang.clone().or_else(|| frontmatter_lang.clone()),
            profile,
            toc: args.style.toc || frontmatter_toc.unwrap_or(false),
            toc_depth: args.style.toc_depth.or(frontmatter_toc_depth),
            html_font_format: HtmlFontFormat::default(),
            font_embedding: args
                .style
                .font_embedding
                .map(crate::FontEmbedding::from)
                .unwrap_or_default(),
        };
        match crate::render_epub(&doc, &opts) {
            Ok(bytes) => Some(bytes),
            Err(e) => return fail_json(70, "render_error", &format!("epub render: {e}"), json),
        }
    } else {
        None
    };

    // SVG poster (bead y0vu): text format, so like HTML it may stream to
    // stdout; with a path it rides the staged write.
    let svg_render = if want_svg {
        let mut opts = crate::svg::SvgOptions {
            theme: theme.clone(),
            toc: args.style.toc || frontmatter_toc.unwrap_or(false),
            toc_depth: args.style.toc_depth.or(frontmatter_toc_depth),
            ..crate::svg::SvgOptions::default()
        };
        if let Some(width) = args.style.svg_width_pt {
            opts.max_width_pt = width;
        }
        // Same host fonts and image bytes (auto-loaded, --pdf-image, remote)
        // as PDF; recoverable problems surface like PDF render warnings.
        let document = crate::apply_profile(&doc, profile);
        match crate::svg::render_svg_with_resources(
            &document,
            &opts,
            &font_assets,
            &pdf_image_assets,
        ) {
            Ok((bytes, _report, warnings)) => {
                for warning in warnings {
                    if json {
                        eprintln!(
                            "{{\"ok\":true,\"event\":\"warning\",\"warning\":\"{}\",\"detail\":\"{}\"}}",
                            warning.code,
                            json_escape(&warning.message)
                        );
                    } else {
                        eprintln!("fmd: warning: {}", warning.message);
                    }
                }
                Some(bytes)
            }
            Err(e) => return fail_render(e, json),
        }
    } else {
        None
    };

    let mut file_outputs = Vec::new();
    // --search-index: deterministic JSON sidecar for docs-site search (r9z4).
    // Built from the same AST; rides the staged write so a failure anywhere
    // rolls back all outputs together.
    let search_index_bytes = if let Some(index_path) = args.search_index.as_deref() {
        let document = crate::apply_profile(&doc, profile);
        let index = crate::search_index::build_full_search_index(&document);
        let bytes = crate::search_index::search_index_json(&index).into_bytes();
        Some((index_path, bytes))
    } else {
        None
    };
    if let Some((path, bytes)) = search_index_bytes.as_ref() {
        file_outputs.push(crate::file_write::OutputFile {
            path,
            bytes: bytes.as_slice(),
        });
    }
    if let (Some(path), Some(bytes)) = (html_path.as_deref(), html_bytes) {
        file_outputs.push(crate::file_write::OutputFile { path, bytes });
    }
    if let (Some(path), Some((_, bytes))) = (pdf_path.as_deref(), pdf_render.as_ref()) {
        file_outputs.push(crate::file_write::OutputFile { path, bytes });
    }
    if let (Some(path), Some(bytes)) = (epub_path.as_deref(), epub_render.as_ref()) {
        file_outputs.push(crate::file_write::OutputFile {
            path,
            bytes: bytes.as_slice(),
        });
    }
    // SVG streams to stdout like HTML when no path derived (stdout case), or
    // rides the staged write when a file path exists.
    if let (Some(path), Some(bytes)) = (svg_path.as_deref(), svg_render.as_ref())
        && !is_stdout_path(path)
    {
        file_outputs.push(crate::file_write::OutputFile {
            path,
            bytes: bytes.as_slice(),
        });
    }
    let staged_result =
        if let (Some(path), Some(opts)) = (html_path.as_deref(), streamed_html_options.as_ref()) {
            crate::file_write::write_outputs_staged_with(&file_outputs, path, |writer| {
                crate::html::render_to_writer(&doc, opts, writer)
            })
            .map(Some)
        } else {
            crate::file_write::write_outputs_staged(&file_outputs).map(|()| None)
        };
    let streamed_html_bytes = match staged_result {
        Ok(bytes) => bytes,
        Err(err) => {
            return fail_json(
                73,
                "output_error",
                &format!("writing {}: {}", err.path.display(), err.source),
                json,
            );
        }
    };
    if let (Some(path), Some(bytes)) = (html_path.as_deref(), streamed_html_bytes) {
        report_write("html", path, bytes, json);
    } else if let Some(opts) = streamed_html_options.as_ref() {
        let mut stdout = std::io::BufWriter::with_capacity(64 * 1024, std::io::stdout().lock());
        match crate::html::render_to_writer(&doc, opts, &mut stdout).and_then(|_| stdout.flush()) {
            Ok(()) => {}
            Err(error) if error.kind() == IoErrorKind::BrokenPipe => {}
            Err(error) => {
                return fail_json(
                    74,
                    "output_error",
                    &format!("writing stdout: {error}"),
                    json,
                );
            }
        }
    }

    if let (Some(path), Some(bytes)) = (html_path.as_deref(), html_bytes) {
        report_write("html", path, bytes.len(), json);
    } else if let Some(bytes) = html_bytes {
        let mut stdout = std::io::stdout().lock();
        match stdout.write_all(bytes) {
            Ok(()) => {}
            // The reader closed early (e.g. `fmd doc.md | head`). A broken
            // pipe is a clean exit, matching `emit_stdout` for the
            // discovery/config commands — the "stdout is data, exit codes
            // are stable when piped" contract must hold for the primary
            // rendered-document path too, not just metadata output.
            Err(e) if e.kind() == IoErrorKind::BrokenPipe => {}
            Err(e) => {
                return fail_json(74, "output_error", &format!("writing stdout: {e}"), json);
            }
        }
    }

    if let Some(bytes) = epub_render.as_ref() {
        if let Some(path) = epub_path.as_deref() {
            report_write("epub", path, bytes.len(), json);
        } else if let Err(code) = emit_document_stdout(bytes, json) {
            return code;
        }
    }
    if let Some(bytes) = svg_render.as_ref() {
        match svg_path.as_deref() {
            Some(path) if !is_stdout_path(path) => report_write("svg", path, bytes.len(), json),
            _ => {
                let mut stdout = std::io::stdout().lock();
                match stdout.write_all(bytes) {
                    Ok(()) => {}
                    Err(e) if e.kind() == IoErrorKind::BrokenPipe => {}
                    Err(e) => {
                        return fail_json(
                            74,
                            "stdout_error",
                            &format!("writing stdout: {e}"),
                            json,
                        );
                    }
                }
            }
        }
    }
    if let Some((_, bytes)) = search_index_bytes.as_ref()
        && let Some(path) = args.search_index.as_deref()
    {
        report_write("search-index", path, bytes.len(), json);
    }

    if let Some((warnings, bytes)) = pdf_render.as_ref() {
        report_pdf_warnings(warnings, json);
        if let Some(path) = pdf_path.as_deref() {
            report_write("pdf", path, bytes.len(), json);
        } else if let Err(code) = emit_document_stdout(bytes, json) {
            return code;
        }
    } else {
        // PDF `render_warnings` is not run on HTML-only output; still surface
        // a weight pin that did not instance so the drop is not silent.
        report_font_pin_warnings(&font_assets, json);
    }

    if let Some(preview_html) = preview_html {
        *preview_html = html_render;
    }
    ExitCode::SUCCESS
}

/// `fmd verify` — render through the same layout+pagination pipeline the PDF
/// writer uses and emit a stable-schema JSON report: per-page text runs,
/// internal-anchor audit, render warnings, horizontal overflow findings, and
/// a content digest (beads yo83.1-3). Exit codes: 0 clean, 1 findings, 2/66
/// usage/input errors, 70 font load failure.
///
/// --links (fjzd): external http(s) link check. HEAD first via the system
/// curl (wget fallback), ranged GET when HEAD is unsupported; results cached
/// as JSONL (url, status, checked_unix) with a TTL. NEVER part of default
/// verify — network is non-deterministic by definition. All fetches honor the
/// project user agent.
fn check_external_links(
    doc: &crate::Document,
    timeout_secs: u64,
    cache_path: Option<&std::path::Path>,
    ttl_secs: u64,
    json: bool,
) -> Vec<crate::verify::VerifyFinding> {
    use std::collections::BTreeMap;

    let urls = collect_external_links(doc);
    if urls.is_empty() {
        return Vec::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    // Cache: read JSONL entries within TTL.
    let mut cache: BTreeMap<String, (u16, u64)> = BTreeMap::new();
    if let Some(path) = cache_path
        && let Ok(text) = std::fs::read_to_string(path)
    {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            // entry: {"url":..,"status":NNN,"ok":bool,"checked":NNN}
            let Some((url, status, _, checked)) = parse_cache_line(line) else {
                continue;
            };
            cache.insert(url, (status, checked));
        }
    }

    let mut findings = Vec::new();
    let mut out_cache: BTreeMap<String, (u16, bool, u64)> = BTreeMap::new();
    for url in &urls {
        let (status, checked) = cache
            .get(url)
            .copied()
            .filter(|(_, checked)| now.checked_sub(*checked).is_some_and(|age| age <= ttl_secs))
            .unwrap_or_else(|| (check_one_link(url, timeout_secs), now));
        // The observed status is authoritative, including legacy records that
        // wrote ok=false for a HEAD redirect. A cache hit is not a new probe.
        let ok = (200..400).contains(&status);
        out_cache.insert(url.clone(), (status, ok, checked));
        if !ok {
            findings.push(crate::verify::VerifyFinding {
                code: "link_broken",
                detail: format!("external link {url} returned HTTP {status}"),
            });
        } else if (300..400).contains(&status) {
            findings.push(crate::verify::VerifyFinding {
                code: "link_redirected",
                detail: format!("external link {url} redirected (HTTP {status})"),
            });
        }
    }

    // Persist the cache (fresh entries only; concurrent writers last-wins).
    if let Some(path) = cache_path
        && !out_cache.is_empty()
    {
        let mut text = String::new();
        for (url, (status, ok, checked)) in &out_cache {
            let esc = url.replace('\\', "\\\\").replace('"', "\\\"");
            text.push_str(&format!(
                "{{\"url\":\"{esc}\",\"status\":{status},\"ok\":{ok},\"checked\":{checked}}}\n"
            ));
        }
        if let Err(e) = crate::file_write::write_outputs_staged(&[crate::file_write::OutputFile {
            path,
            bytes: text.as_bytes(),
        }]) {
            eprintln!(
                "fmd: warning: could not write link cache {}: {}",
                e.path.display(),
                e.source
            );
        }
    }
    if json {
        eprintln!(
            "fmd: checked {} external link(s), {} broken",
            urls.len(),
            findings.iter().filter(|f| f.code == "link_broken").count()
        );
    }
    findings
}

fn parse_cache_line(line: &str) -> Option<(String, u16, bool, u64)> {
    // Minimal, allocation-light JSON field scrape for our own fixed shape.
    let pick = |key: &str| -> Option<String> {
        let pat = format!("\"{key}\":");
        let start = line.find(&pat)? + pat.len();
        let rest = &line[start..];
        let rest = rest.strip_prefix(' ').unwrap_or(rest);
        if let Some(stripped) = rest.strip_prefix('"') {
            let end = stripped.find('"')?;
            Some(stripped[..end].replace("\\\\", "\\").replace("\\\"", "\""))
        } else {
            let end = rest.find([',', '}']).unwrap_or(rest.len());
            Some(rest[..end].to_string())
        }
    };
    let url = pick("url")?;
    let status: u16 = pick("status")?.parse().ok()?;
    let ok: bool = pick("ok")?.parse().ok()?;
    let checked: u64 = pick("checked")?.parse().ok()?;
    Some((url, status, ok, checked))
}

/// One link probe: HEAD, then a ranged GET when HEAD fails (405/501), via the
/// system curl or wget. Return the first-hop HTTP status, or zero on failure.
fn check_one_link(url: &str, timeout_secs: u64) -> u16 {
    let ua = "--user-agent";
    let ua_owned = format!("fmd/{}", crate::VERSION);
    let ua_val = ua_owned.as_str();
    let timeout = timeout_secs.to_string();
    let head = |program: &str| -> Option<u16> {
        let args: Vec<String> = match program {
            "curl" => vec![
                "-sS".into(),
                "-o".into(),
                "/dev/null".into(),
                "-w".into(),
                "%{http_code}".into(),
                "--max-time".into(),
                timeout.clone(),
                "--no-location".into(),
                "-I".into(),
                ua.into(),
                ua_val.into(),
                url.into(),
            ],
            _ => vec![
                "--server-response".into(),
                "--spider".into(),
                "--max-redirect=0".into(),
                format!("--timeout={timeout}"),
                ua.into(),
                ua_val.into(),
                url.into(),
            ],
        };
        let out = std::process::Command::new(program)
            .args(&args)
            .output()
            .ok()?;
        // curl -w %{http_code} writes the code to stdout; wget
        // --server-response writes headers to stderr. Read the right stream.
        let text = if program == "curl" {
            String::from_utf8_lossy(&out.stdout)
        } else {
            String::from_utf8_lossy(&out.stderr)
        };
        let code: u16 = if program == "curl" {
            // curl's -w output is exactly "NNN\n".
            text.trim()
                .chars()
                .take(3)
                .collect::<String>()
                .parse()
                .ok()?
        } else {
            // wget's --server-response stderr contains lines like
            // "  HTTP/1.1 200 OK"; find the last one and take the code.
            text.lines().rev().find_map(|l| {
                let trimmed = l.trim();
                let rest = trimmed.strip_prefix("HTTP/")?;
                let after_version = rest.split_once(' ')?.1;
                let code_str: String = after_version
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                code_str.parse().ok()
            })?
        };
        Some(code)
    };
    for program in ["curl", "wget"] {
        if let Some(status) = head(program)
            && !matches!(status, 405 | 501)
        {
            return status;
        }
    }
    // GET fallback (range-limited so we never download bodies).
    let timeout_str = timeout_secs.to_string();
    let out = std::process::Command::new("curl")
        .args([
            "-sS",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "--max-time",
            timeout_str.as_str(),
            "--no-location",
            "--range",
            "0-0",
            ua,
            ua_val,
            url,
        ])
        .output();
    match out {
        Ok(o) => {
            let text = String::from_utf8_lossy(&o.stdout);
            text.trim().parse().unwrap_or(0)
        }
        Err(_) => 0,
    }
}

fn collect_external_links(doc: &crate::Document) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    fn inlines(
        inl: &[crate::Inline],
        out: &mut Vec<String>,
        seen: &mut std::collections::BTreeSet<String>,
    ) {
        for i in inl {
            match i {
                crate::Inline::Link { dest, content, .. } => {
                    let d = dest.as_str();
                    if remote_image_url(d).is_some() && seen.insert(d.to_owned()) {
                        out.push(d.to_string());
                    }
                    inlines(content, out, seen);
                }
                crate::Inline::Emphasis(c)
                | crate::Inline::Strong(c)
                | crate::Inline::Strikethrough(c) => inlines(c, out, seen),
                _ => {}
            }
        }
    }
    fn blocks(
        blk: &[crate::Block],
        out: &mut Vec<String>,
        seen: &mut std::collections::BTreeSet<String>,
    ) {
        for b in blk {
            match b {
                crate::Block::Paragraph(i) | crate::Block::Heading { inlines: i, .. } => {
                    inlines(i, out, seen);
                }
                crate::Block::BlockQuote(inner)
                | crate::Block::FootnoteDefinition { blocks: inner, .. } => {
                    blocks(inner, out, seen)
                }
                crate::Block::List(list) => {
                    for item in &list.items {
                        blocks(&item.blocks, out, seen);
                    }
                }
                crate::Block::Table(table) => {
                    for cell in table.head.iter().chain(table.rows.iter().flatten()) {
                        inlines(cell, out, seen);
                    }
                }
                crate::Block::DefinitionList(items) => {
                    for item in items {
                        for text in item.terms.iter().chain(&item.definitions) {
                            inlines(text, out, seen);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    blocks(&doc.blocks, &mut out, &mut seen);
    out
}

fn run_verify(args: VerifyArgs, global_json: bool, no_color: bool, no_config: bool) -> ExitCode {
    // Agent/CI pipes get JSON without `--json` (VERIFY_RECIPE, `> report.json`).
    // A TTY without `--json` gets the caret report. `--json` / global `--json`
    // always force the schema.
    let json = global_json || args.json || !std::io::stdout().is_terminal();
    let (_, profile) = match load_profile_config(args.profile.as_deref(), no_config, json) {
        Ok(configured) => configured,
        Err(code) => return code,
    };
    let mut layout = match args.layout.admit(&args.input, profile, json) {
        Ok(layout) => layout,
        Err(code) => return code,
    };
    let Some(path_str) = args.input.to_str() else {
        return fail_json(
            64,
            "usage_error",
            "verify input path must be valid UTF-8",
            json,
        );
    };
    let src = match read_input(Some(path_str), None, args.max_input_bytes) {
        Ok(s) => s,
        Err(e) => return fail_json(66, "input_error", &format!("reading input: {e}"), json),
    };
    let mut prepared =
        match verify_sources::prepare(src, &args.input, args.max_input_bytes, profile) {
            Ok(prepared) => prepared,
            Err((code, kind, message)) => return fail_json(code, kind, &message, json),
        };
    if !no_config {
        prepared.inputs.insert(&config_path());
    }
    // Link checking may write a cache, but verification must preserve the
    // document and active grammar configuration it just read. Admit the
    // destination before rendering or making
    // network requests, with the same alias-aware protection as publications.
    // Without --links no cache is read or written. Stdin can still authorize
    // explicit image/font inputs, which acquire the same protection below.
    let cache = args.links.then_some(args.links_cache.as_deref()).flatten();
    if let Err(code) = verify_options::check_cache(&prepared.inputs, cache, json) {
        return code;
    }
    let src = prepared.text;
    let (doc, diagnostics) = if args.layout.smart_punctuation() {
        crate::parse::parse_smart_with_diagnostics(&src, profile)
    } else {
        let mut parsed = crate::parse_markdown_spanned_with_profile(&src, profile);
        let diagnostics = std::mem::take(&mut parsed.diagnostics);
        (parsed.into_document(), diagnostics)
    };
    let parse_findings = diagnostics
        .iter()
        .map(|diagnostic| crate::verify::VerifyFinding {
            code: diagnostic.code,
            detail: format!(
                "{} ({}source bytes {}..{})",
                diagnostic.message,
                if prepared.expanded { "expanded " } else { "" },
                diagnostic.span.start,
                diagnostic.span.end,
            ),
        })
        .collect();
    if let Err(code) = args.layout.load(
        &mut layout,
        &doc,
        &args.input,
        &mut prepared.inputs,
        cache,
        json,
    ) {
        return code;
    }
    // Explicit options/assets reproduce the selected PDF layout. Omission
    // keeps the historical default layout; only the grammar inherits config.
    let opts = layout.options;
    let report = match crate::verify::verify_pdf_result(&doc, &opts) {
        Ok(report) => crate::verify::with_extra_findings(report, parse_findings),
        Err(error) => return fail_json(70, error.code(), &error.to_string(), json),
    };
    if let Err(error) = page_budget::check_count(report.page_count as u64, opts.fit_to_pages) {
        return fail_json(70, error.code, &error.message, json);
    }
    let report = if args.a11y {
        crate::verify::filter_a11y(report)
    } else {
        report
    };
    // --links (fjzd): external link check via the system fetcher. Adds
    // link_broken / link_redirected findings; pure addition, never in the
    // default path (network is non-deterministic by definition).
    let report = if args.links {
        // Audit every link actually present in the PDF baseline, including
        // safe HTML and complete note bodies, through the same preparation.
        let published = crate::transform_footnotes_for_pdf(&doc, &opts);
        let extra = check_external_links(
            &published,
            args.links_timeout_secs,
            args.links_cache.as_deref(),
            args.links_ttl_secs,
            json,
        );
        crate::verify::with_extra_findings(report, extra)
    } else {
        report
    };
    let out_status = if json {
        // JSON contract: stdout carries the report, nothing else. The schema
        // is pinned by golden fixtures and must stay caret-free.
        emit_stdout(&crate::verify::to_json(&report))
    } else {
        // Human mode: caret blocks for each finding pointing back into the
        // source markdown. Color follows stdout (the actual sink), not stderr,
        // so `fmd verify file.md > out.txt` never embeds ANSI.
        let mode = if no_color {
            crate::caret::ColorMode::Never
        } else {
            crate::caret::ColorMode::from_env()
        };
        let style = crate::caret::style_for_stderr(mode, std::io::stdout().is_terminal(), None);
        // These coordinates describe the expanded buffer. Never label them
        // as byte/line positions in the unexpanded primary file.
        let expanded_label = format!("{path_str} (expanded includes)");
        let label = if prepared.expanded {
            expanded_label.as_str()
        } else {
            path_str
        };
        let human = crate::verify::to_human(&report, &src, Some(label), style);
        emit_stdout(&human)
    };
    if out_status != ExitCode::SUCCESS {
        return out_status;
    }
    if report.verdict == "clean" {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
#[cfg(feature = "batch")]
fn run_batch(mut args: BatchArgs, global_json: bool, no_config: bool) -> ExitCode {
    use crate::batch::{self, BatchOptions, BatchPlan, OutputFormat};

    let json = global_json || args.json;
    let font_inputs = match parse_host_font_args(&args.style, json) {
        Ok(fonts) => fonts,
        Err(code) => return code,
    };
    if let Err(code) = validate_running_image_target(&args.style, args.to, json) {
        return code;
    }
    let pdf_a = match parse_pdf_a_settings(&args.style, args.to, json) {
        Ok(settings) => settings,
        Err(code) => return code,
    };

    // `--workers 0` would otherwise collapse into "unset" (automatic sizing);
    // reject it explicitly so the flag never silently means the opposite.
    if args.workers == Some(0) {
        return fail_json(
            64,
            "usage_error",
            "--workers must be at least 1 (omit --workers for automatic sizing)",
            json,
        );
    }

    // Batch cannot stream, so `--out-dir -` is meaningless; refuse it (as the
    // docs promise) instead of silently creating a directory literally named
    // `-` and writing every output into it.
    if args.out_dir.as_deref() == Some(Path::new("-")) {
        return fail_json(
            64,
            "usage_error",
            "--out-dir '-' is not valid (batch writes files, it cannot stream); pass a real directory or omit --out-dir",
            json,
        );
    }

    let config = match load_config(no_config) {
        Ok(config) => config,
        Err(e) => return fail_json(66, "config_error", &format!("reading config: {e}"), json),
    };
    let mut input_paths = Vec::new();
    if !no_config {
        input_paths.push(config_path());
    }
    apply_config_render_defaults(&mut args.style, &config.render);
    let mut theme = config.to_theme_with_appearance(args.style.appearance);
    if let Err(message) =
        theme.apply_color_overrides(args.style.theme_colors.iter().map(String::as_str))
    {
        return fail_json(64, "usage_error", &message, json);
    }
    if let Some(font) = args.font {
        theme = theme.with_font(font.into());
    }
    let pdf_spacing = match apply_pdf_page_style(&args.style, args.to, &config, &mut theme, json) {
        Ok(enabled) => enabled,
        Err(code) => return code,
    };
    let css_path = args.css.clone().or_else(|| config.custom_css.clone());
    let custom_css = match css_path.as_deref() {
        Some(p) => match read_stylesheet(p) {
            Ok(s) => {
                input_paths.push(p.to_path_buf());
                Some(s)
            }
            Err(e) => {
                return fail_json(
                    66,
                    "input_error",
                    &format!("reading stylesheet {}: {e}", p.display()),
                    json,
                );
            }
        },
        None => None,
    };

    let format = match args.to {
        Target::Html => OutputFormat::Html,
        Target::Pdf => OutputFormat::Pdf,
        Target::Both => OutputFormat::Both,
        // One single-chapter EPUB / SVG poster per input; a multi-file book
        // with shared navigation is `fmd book`.
        Target::Epub => OutputFormat::Epub,
        Target::Svg => OutputFormat::Svg,
        Target::InteractiveHtml => {
            return fail_json(
                64,
                "usage_error",
                "--to interactive-html is not supported in batch (each workspace embeds its own editor); render it per file with fmd render",
                json,
            );
        }
    };
    // Only PDF output consults SOURCE_DATE_EPOCH, so an HTML-only batch must not
    // fail on a malformed value it never uses (matches single-render behavior).
    let want_pdf = matches!(format, OutputFormat::Pdf | OutputFormat::Both);
    let pdf_epoch = if want_pdf {
        match source_date_epoch() {
            Ok(epoch) => epoch,
            Err(e) => return fail_json(64, "usage_error", &e, json),
        }
    } else {
        None
    };

    let continue_on_error = args.continue_on_error;
    let batch::ExpandedInputs {
        inputs,
        errors: expand_errors,
    } = batch::expand_inputs(&args.inputs);

    // In strict mode (the default) any unexpandable path aborts the whole run
    // (exit 66), as before. With --continue-on-error the bad paths are recorded
    // as per-file failures in the receipt and the valid files still render.
    if !continue_on_error && let Some(first) = expand_errors.first() {
        return fail_json(
            66,
            "input_error",
            &format!("expanding {}: {}", first.path.display(), first.message),
            json,
        );
    }
    if inputs.is_empty() {
        let msg = if expand_errors.is_empty() {
            "no Markdown inputs found (files/dirs expanded to nothing)".to_string()
        } else {
            format!(
                "no readable Markdown inputs ({} path(s) could not be expanded)",
                expand_errors.len()
            )
        };
        return fail_json(66, "input_error", &msg, json);
    }

    // Shared render style (the same flags as `fmd render`). Per-file images
    // are still auto-loaded next to each input by the batch engine.
    let style = &args.style;
    if style.svg_width_pt.is_some() && !matches!(args.to, Target::Svg) {
        return fail_json(
            64,
            "usage_error",
            "--svg-width-pt requires --to svg in fmd batch",
            json,
        );
    }
    let font_scale = match parse_font_scale_arg(style, json) {
        Ok(scale) => scale,
        Err(code) => return code,
    };
    if let Some(scale) = font_scale {
        theme = theme.with_font_scale(scale);
    }
    let profile = match parse_profile_arg(style, json) {
        Ok(profile) => profile,
        Err(code) => return code,
    };
    let font_assets = match font_inputs.load(&mut input_paths) {
        Ok(assets) => assets,
        Err(HostFontError::Usage(e)) => return fail_json(64, "usage_error", &e, json),
        Err(HostFontError::Input(e)) => return fail_json(66, "input_error", &e, json),
    };
    let explicit_images = match read_pdf_image_assets_recording(
        &style.pdf_images,
        style.max_pdf_image_bytes,
        &running_image_destinations(&style.running),
        &mut input_paths,
    ) {
        Ok(assets) => assets,
        Err(PdfImageError::Usage(e)) => return fail_json(64, "usage_error", &e, json),
        Err(PdfImageError::Input(e)) => return fail_json(66, "input_error", &e, json),
    };
    let html = HtmlOptions {
        theme: theme.clone(),
        title: style.title.clone(),
        author: style.author.clone(),
        custom_css,
        allow_raw_html: style.allow_html,
        font_assets: font_assets.clone(),
        image_assets: explicit_images.clone(),
        lang: style.lang.clone(),
        profile,
        toc: style.toc,
        toc_depth: style.toc_depth,
        html_font_format: style
            .html_font_format
            .map(HtmlFontFormat::from)
            .unwrap_or_default(),
        font_embedding: style
            .font_embedding
            .map(crate::FontEmbedding::from)
            .unwrap_or_default(),
    };
    pdf_spacing.apply(&mut theme.spacing);
    let pdf = PdfOptions {
        theme,
        title: style.title.clone(),
        author: style.author.clone(),
        lang: style.lang.clone(),
        profile,
        metadata_epoch_seconds: pdf_epoch,
        allow_raw_html: style.allow_html,
        code_line_numbers: style.pdf_line_numbers,
        page_numbers: style.running.pdf_page_numbers,
        footnote_backlinks: style
            .pdf_footnote_backlinks
            .or(config.render.pdf_footnote_backlinks)
            .unwrap_or(false),
        split_footnotes: style
            .pdf_split_footnotes
            .or(config.render.pdf_split_footnotes)
            .unwrap_or(false),
        use_theme_spacing: pdf_spacing.enabled,
        running: pdf_running_content(&style.running),
        base_font_size: style
            .pdf_base_font_size
            .or_else(|| font_scale.map(|s| s.pdf_base_pt())),
        heading_scale: style.pdf_heading_scale,
        h1_scale: style.pdf_h1_scale,
        table_font_size: style.pdf_table_font_size,
        image_assets: explicit_images,
        font_assets,
        toc: style.toc,
        toc_depth: style.toc_depth,
        fit_to_pages: style.fit_to_pages,
        microtype: microtype_options(style.microtype, style.microtype_expansion),
        gradual_demerits: style.typography_homogeneous,
        river_penalty: style.typography_antiriver,
        ragged_right: style.pdf_ragged_right.unwrap_or(false),
        pareto_line_breaking: style.typography_pareto,
        optimal_pagination: style.pdf_optimal_pagination,
        strict_pagination: style
            .pdf_strict_pagination
            .or(config.render.pdf_strict_pagination)
            .unwrap_or(false),
    };

    let plan = BatchPlan {
        inputs,
        format,
        out_dir: args.out_dir.clone(),
    };
    let opts = BatchOptions {
        html,
        pdf,
        mode: args.batch_mode.into(),
        workers: args.workers,
        mem_budget: args.mem_budget,
        continue_on_error,
        timeout_secs: args.timeout,
        max_input_bytes: args.max_input_bytes,
        max_pdf_image_bytes: args.style.max_pdf_image_bytes,
    };

    report_pdf_a(pdf_a, json);
    let shell = batch::BatchShell::new(
        (!args.style.no_remote_images).then_some(args.style.remote_image_timeout_secs),
        args.style.embed_remote_images,
        args.style.svg_width_pt,
    );
    // Batch reads per-document defaults from this snapshot, so an explicit
    // flag (including =false) replaces the configured value for every worker.
    let mut batch_defaults = config.render.clone();
    if let Some(smart) = args.style.smart_punctuation {
        batch_defaults.smart_punctuation = Some(smart);
    }
    match batch::run_batch_blocking_with_protected_inputs(
        plan,
        &opts,
        &input_paths,
        &batch_defaults,
        pdf_a,
        Some(&shell),
    ) {
        Ok(mut receipt) => {
            for warning in shell.take_warnings() {
                if json {
                    eprintln!(
                        "{{\"ok\":true,\"event\":\"warning\",\"input\":\"{}\",\"warning\":\"{}\",\"detail\":\"{}\"}}",
                        json_escape(&warning.input.to_string_lossy()),
                        warning.code,
                        json_escape(&warning.message),
                    );
                } else {
                    eprintln!(
                        "fmd: warning: {}: {}",
                        warning.input.display(),
                        warning.message
                    );
                }
            }
            // Record any unexpandable paths as per-file failures. Strict mode
            // already returned above, so this only runs under --continue-on-error
            // (or when there were no expansion errors at all).
            for e in &expand_errors {
                receipt.files.push(batch::FileEntry::expansion_failure(
                    &e.path,
                    e.message.clone(),
                ));
            }
            receipt.files.sort_by(|a, b| a.input.cmp(&b.input));
            // stdout is data (the receipt JSON) only with --json; otherwise a
            // human summary goes to stderr and stdout stays empty. A broken pipe
            // is swallowed here so it never panics or overrides the batch result
            // exit code computed below. Any other stdout write failure is an
            // output error and must not be hidden behind the batch status.
            let mut stdout_status = ExitCode::SUCCESS;
            if json {
                stdout_status = emit_stdout(&receipt.to_json());
            } else {
                eprintln!(
                    "fmd batch: {} ok, {} failed, {} skipped across {} input(s) on {} worker(s)",
                    receipt.ok_count(),
                    receipt.failed_count(),
                    receipt.skipped_count(),
                    receipt.files.len(),
                    receipt.workers,
                );
            }
            if stdout_status != ExitCode::SUCCESS {
                return stdout_status;
            }
            let total = receipt.files.len();
            // A cancelled run (the `--timeout` deadline fired) leaves not-yet-started
            // inputs *skipped*, not rendered. The documented contract is "0 = all
            // inputs rendered", so a partial cancellation (some ok, none failed, but
            // work skipped) must not report success — otherwise an agent keying on the
            // exit code alone believes the batch finished. A fully-cancelled run
            // already exits non-zero via `ok_count() == 0`; this covers the partial case.
            let hard_failure = (!continue_on_error && receipt.failed_count() > 0)
                || (total > 0 && receipt.ok_count() == 0)
                || receipt.cancelled;
            if hard_failure {
                // Return the documented exit code for the FIRST failure's
                // category, so agents keying on exit codes get the same
                // 66/70/73 distinction as a single render instead of a blanket
                // 70 (docs/BATCH_ORCHESTRATION.md). No typed failure (e.g. an
                // all-skipped cancelled run) falls back to 70.
                let code = match receipt.first_failure_kind() {
                    Some(batch::FileErrorKind::Input) => 66,
                    Some(batch::FileErrorKind::Output) => 73,
                    Some(batch::FileErrorKind::Render) | None => 70,
                };
                ExitCode::from(code)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e) => fail_json(70, "render_error", &format!("batch failed: {e}"), json),
    }
}

fn run_config(args: ConfigArgs, global_json: bool, no_config: bool) -> ExitCode {
    let command = args
        .command
        .unwrap_or(ConfigCommand::Show(ConfigShowArgs { json: false }));
    match command {
        ConfigCommand::Show(args) => {
            let json = global_json || args.json;
            let config = match load_config(no_config) {
                Ok(config) => config,
                Err(e) => {
                    return fail_json(66, "config_error", &format!("reading config: {e}"), json);
                }
            };
            print_config_show(&config, json)
        }
        ConfigCommand::Get(args) => {
            let json = global_json || args.json;
            let config = match load_config(no_config) {
                Ok(config) => config,
                Err(e) => {
                    return fail_json(66, "config_error", &format!("reading config: {e}"), json);
                }
            };
            let Some(value) = config.get_resolved(&args.key) else {
                return fail_json(
                    64,
                    "usage_error",
                    &format!(
                        "unknown config key `{}`; supported keys: {}",
                        args.key,
                        CONFIG_KEYS.join(", ")
                    ),
                    json,
                );
            };
            let out = if json {
                format!(
                    "{{\"ok\":true,\"key\":\"{}\",\"value\":\"{}\",\"path\":\"{}\"}}",
                    json_escape(&args.key),
                    json_escape(&value),
                    json_escape(&config_path().display().to_string())
                )
            } else {
                value
            };
            emit_stdout(&out)
        }
        ConfigCommand::Set(args) => {
            let json = global_json || args.json;
            if no_config {
                return fail_json(
                    64,
                    "usage_error",
                    "`config set` cannot be combined with --no-config",
                    json,
                );
            }
            let mut config = match FmdConfig::load_default() {
                Ok(config) => config,
                Err(e) => {
                    return fail_json(66, "config_error", &format!("reading config: {e}"), json);
                }
            };
            if let Err(e) = config.set_key_value(&args.key, &args.value) {
                return fail_json(64, "usage_error", &e, json);
            }
            let path = match config.save_default() {
                Ok(path) => path,
                Err(e) => {
                    return fail_json(73, "config_error", &format!("writing config: {e}"), json);
                }
            };
            let value = config.get_resolved(&args.key).unwrap_or_default();
            let out = if json {
                format!(
                    "{{\"ok\":true,\"event\":\"config_set\",\"key\":\"{}\",\"value\":\"{}\",\"path\":\"{}\"}}",
                    json_escape(&args.key),
                    json_escape(&value),
                    json_escape(&path.display().to_string())
                )
            } else {
                format!("fmd: set {}={} in {}", args.key, value, path.display())
            };
            emit_stdout(&out)
        }
        ConfigCommand::Path(args) => {
            let json = global_json || args.json;
            let path = config_path();
            let out = if json {
                format!(
                    "{{\"ok\":true,\"path\":\"{}\"}}",
                    json_escape(&path.display().to_string())
                )
            } else {
                path.display().to_string()
            };
            emit_stdout(&out)
        }
    }
}

fn print_config_show(config: &FmdConfig, json: bool) -> ExitCode {
    let path = config_path();
    let out = if json {
        format!(
            "{{\"ok\":true,\"path\":\"{}\",\"config\":{},\"theme\":{}}}",
            json_escape(&path.display().to_string()),
            config.to_json(),
            config.to_theme().to_config_json()
        )
    } else {
        let mut lines = vec![
            "fmd config".to_string(),
            format!("  path: {}", path.display()),
        ];
        for key in CONFIG_KEYS {
            if let Some(value) = config.get_resolved(key) {
                lines.push(format!("  {key}: {value}"));
            }
        }
        lines.join("\n")
    };
    emit_stdout(&out)
}

fn load_config(no_config: bool) -> std::result::Result<FmdConfig, crate::config::ConfigError> {
    if no_config {
        Ok(FmdConfig::default())
    } else {
        FmdConfig::load_default()
    }
}

fn read_input(input: Option<&str>, text: Option<&str>, max_bytes: u64) -> std::io::Result<String> {
    if let Some(raw) = text {
        if raw.len() as u64 > max_bytes {
            return Err(input_too_large(
                "raw --text input",
                raw.len() as u64,
                max_bytes,
            ));
        }
        return Ok(raw.to_string());
    }
    if input == Some("-") || input.is_none() {
        let stdin = std::io::stdin();
        let bytes = read_limited(stdin.lock(), max_bytes, "stdin input")?;
        string_from_input_bytes(bytes)
    } else {
        let path = input.unwrap_or_default();
        let label = format!("input file {path}");
        let initial_cap = if let Ok(meta) = std::fs::metadata(path) {
            if meta.len() > max_bytes {
                return Err(input_too_large(&label, meta.len(), max_bytes));
            }
            usize::try_from(meta.len()).unwrap_or(0)
        } else {
            0
        };
        let file = std::fs::File::open(path)?;
        let bytes =
            read_limited_with_capacity(file, max_bytes, initial_cap, &label, "--max-input-bytes")?;
        string_from_input_bytes(bytes)
    }
}

fn read_limited<R: Read>(reader: R, max_bytes: u64, label: &str) -> std::io::Result<Vec<u8>> {
    read_limited_with_flag(reader, max_bytes, label, "--max-input-bytes")
}

fn read_limited_with_flag<R: Read>(
    reader: R,
    max_bytes: u64,
    label: &str,
    flag: &str,
) -> std::io::Result<Vec<u8>> {
    read_limited_with_capacity(reader, max_bytes, 0, label, flag)
}

fn read_limited_with_capacity<R: Read>(
    reader: R,
    max_bytes: u64,
    initial_cap: usize,
    label: &str,
    flag: &str,
) -> std::io::Result<Vec<u8>> {
    let cap = initial_cap.min(usize::try_from(max_bytes).unwrap_or(usize::MAX));
    let mut bytes = Vec::with_capacity(cap);
    let mut limited = reader.take(max_bytes.saturating_add(1));
    limited.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(size_limit_error(label, bytes.len() as u64, max_bytes, flag));
    }
    Ok(bytes)
}

fn string_from_input_bytes(bytes: Vec<u8>) -> std::io::Result<String> {
    String::from_utf8(bytes)
        .map_err(|e| Error::new(IoErrorKind::InvalidData, format!("input is not UTF-8: {e}")))
}

fn read_stylesheet(path: &Path) -> std::io::Result<String> {
    let label = format!("stylesheet {}", path.display());
    if let Ok(meta) = std::fs::metadata(path)
        && meta.len() > MAX_STYLESHEET_BYTES
    {
        return Err(size_limit_error(
            &label,
            meta.len(),
            MAX_STYLESHEET_BYTES,
            "the stylesheet size limit",
        ));
    }
    let file = std::fs::File::open(path)?;
    let bytes = read_limited_with_flag(
        file,
        MAX_STYLESHEET_BYTES,
        &label,
        "the stylesheet size limit",
    )?;
    string_from_input_bytes(bytes)
}

fn input_too_large(label: &str, observed: u64, max_bytes: u64) -> Error {
    size_limit_error(label, observed, max_bytes, "--max-input-bytes")
}

fn pdf_image_too_large(label: &str, observed: u64, max_bytes: u64) -> Error {
    size_limit_error(label, observed, max_bytes, "--max-pdf-image-bytes")
}

fn size_limit_error(label: &str, observed: u64, max_bytes: u64, flag: &str) -> Error {
    Error::new(
        IoErrorKind::InvalidData,
        format!("{label} is {observed} bytes; exceeds {flag} {max_bytes}"),
    )
}

/// A `--pdf-image` failure, tagged with the exit-code category it maps to: a
/// malformed spec is a usage error (64), while a missing/unreadable/oversized
/// file is an input error (66).
enum PdfImageError {
    Usage(String),
    Input(String),
}

fn parse_host_font_args(style: &RenderStyleArgs, json: bool) -> Result<HostFonts, ExitCode> {
    HostFonts::parse(
        &style.pdf_fonts,
        &style.pdf_font_weights,
        &style.pdf_font_faces,
    )
    .map_err(|message| fail_json(64, "usage_error", &message, json))
}

fn report_font_pin_warnings(assets: &FontAssets, json: bool) {
    for slot in FontAssetSlot::ALL {
        let Some(weight) = assets.slot_weight(slot) else {
            continue;
        };
        if !font_pin_ignored_static(assets, slot) {
            continue;
        }
        let warning = RenderWarning::FontWeightIgnoredStatic {
            slot: slot.as_str().to_string(),
            weight,
        };
        if json {
            eprintln!(
                "{{\"ok\":true,\"event\":\"warning\",\"warning\":\"{}\",\"detail\":\"{}\"}}",
                warning.code(),
                json_escape(&warning.message())
            );
        } else {
            eprintln!("fmd: warning: {}", warning.message());
        }
    }
}

/// A static host face cannot honor a pin. A failed variable instance is a
/// render error, while a pin with no host bytes remains the bundled no-op.
fn font_pin_ignored_static(assets: &FontAssets, slot: FontAssetSlot) -> bool {
    assets
        .resolved_bytes(slot)
        .is_some_and(|bytes| !crate::font_bytes_have_wght(bytes))
}

fn report_font_assets(assets: &FontAssets) {
    let mut slots = 0u32;
    for slot in FontAssetSlot::ALL {
        if assets.slot_bytes(slot).is_some() {
            slots += 1;
        }
        if let Some(weight) = assets.slot_weight(slot) {
            eprintln!(
                "{{\"ok\":true,\"event\":\"font_instance\",\"slot\":\"{}\",\"weight\":{}}}",
                slot.as_str(),
                weight
            );
        }
    }
    if slots == 0
        && FontAssetSlot::ALL
            .iter()
            .all(|&s| assets.slot_weight(s).is_none())
    {
        return;
    }
    eprintln!("{{\"ok\":true,\"event\":\"font_assets\",\"phase\":\"load\",\"slots\":{slots}}}");
}

fn read_pdf_image_assets_recording(
    specs: &[String],
    max_bytes: u64,
    destination_hints: &[&str],
    input_paths: &mut Vec<PathBuf>,
) -> std::result::Result<Vec<PdfImageAsset>, PdfImageError> {
    let mut assets = Vec::with_capacity(specs.len());
    for spec in specs {
        let (destination, path) =
            parse_pdf_image_spec(spec, destination_hints).map_err(PdfImageError::Usage)?;
        let label = format!("PDF image asset {destination} from {}", path.display());
        let meta = std::fs::metadata(&path)
            .map_err(|e| PdfImageError::Input(format!("reading {label}: {e}")))?;
        if !meta.is_file() {
            return Err(PdfImageError::Input(format!(
                "{label} must be a regular file"
            )));
        }
        if meta.len() > max_bytes {
            return Err(PdfImageError::Input(
                pdf_image_too_large(&label, meta.len(), max_bytes).to_string(),
            ));
        }
        let file = std::fs::File::open(&path)
            .map_err(|e| PdfImageError::Input(format!("reading {label}: {e}")))?;
        let bytes = read_limited_with_flag(file, max_bytes, &label, "--max-pdf-image-bytes")
            .map_err(|e| PdfImageError::Input(format!("reading {label}: {e}")))?;
        input_paths.push(path);
        assets.push(PdfImageAsset::new(destination, bytes));
    }
    Ok(assets)
}

fn auto_pdf_image_base_dir(input: Option<&str>, text: Option<&str>) -> Option<PathBuf> {
    if text.is_some() {
        return None;
    }
    let input = input?;
    if input == "-" {
        return None;
    }
    let input_path = Path::new(input);
    Some(
        input_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf(),
    )
}

#[cfg(test)]
fn append_auto_image_assets(
    doc: &Document,
    base_dir: &Path,
    assets: &mut Vec<PdfImageAsset>,
    max_bytes: u64,
    output_kind: &str,
) -> std::result::Result<(), String> {
    append_auto_image_assets_recording(
        doc,
        base_dir,
        assets,
        max_bytes,
        output_kind,
        &mut Vec::new(),
    )
}

fn append_auto_image_assets_recording(
    doc: &Document,
    base_dir: &Path,
    assets: &mut Vec<PdfImageAsset>,
    max_bytes: u64,
    output_kind: &str,
    input_paths: &mut Vec<PathBuf>,
) -> std::result::Result<(), String> {
    let Ok(canonical_base_dir) = std::fs::canonicalize(base_dir) else {
        return Ok(());
    };
    let mut destinations = Vec::new();
    let lowered_doc = crate::safe_html::lower(doc);
    collect_image_destinations(&lowered_doc.blocks, &mut destinations);
    for destination in destinations {
        let destination = destination.trim();
        if destination.is_empty()
            || assets
                .iter()
                .any(|asset| asset.destination.trim() == destination)
        {
            continue;
        }
        let Some(path) = auto_pdf_image_path(destination, base_dir) else {
            continue;
        };
        let Ok(canonical_path) = std::fs::canonicalize(&path) else {
            continue;
        };
        if !canonical_path.starts_with(&canonical_base_dir) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&canonical_path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let label = format!(
            "auto {output_kind} image asset {destination} from {}",
            path.display()
        );
        if meta.len() > max_bytes {
            return Err(pdf_image_too_large(&label, meta.len(), max_bytes).to_string());
        }
        let file =
            std::fs::File::open(&canonical_path).map_err(|e| format!("reading {label}: {e}"))?;
        let bytes = read_limited_with_flag(file, max_bytes, &label, "--max-pdf-image-bytes")
            .map_err(|e| format!("reading {label}: {e}"))?;
        input_paths.push(canonical_path);
        assets.push(PdfImageAsset::new(destination, bytes));
    }
    Ok(())
}

pub(crate) fn collect_image_destinations<'a>(blocks: &'a [Block], out: &mut Vec<&'a str>) {
    for block in blocks {
        match block {
            Block::Heading { inlines, .. } | Block::Paragraph(inlines) => {
                collect_image_destinations_inlines(inlines, out);
            }
            Block::BlockQuote(inner) => collect_image_destinations(inner, out),
            Block::FootnoteDefinition { blocks: inner, .. } => {
                collect_image_destinations(inner, out);
            }
            Block::List(list) => {
                for item in &list.items {
                    collect_image_destinations(&item.blocks, out);
                }
            }
            Block::DefinitionList(items) => {
                for item in items {
                    for term in &item.terms {
                        collect_image_destinations_inlines(term, out);
                    }
                    for def in &item.definitions {
                        collect_image_destinations_inlines(def, out);
                    }
                }
            }
            Block::Table(table) => {
                for cell in &table.head {
                    collect_image_destinations_inlines(cell, out);
                }
                for row in &table.rows {
                    for cell in row {
                        collect_image_destinations_inlines(cell, out);
                    }
                }
            }
            Block::CodeBlock { .. }
            | Block::ThematicBreak
            | Block::HtmlBlock(_)
            | Block::MathBlock(_)
            | Block::PageBreak => {}
        }
    }
}

fn collect_image_destinations_inlines<'a>(inlines: &'a [Inline], out: &mut Vec<&'a str>) {
    for inline in inlines {
        match inline {
            Inline::Image { dest, .. } => out.push(dest),
            Inline::Emphasis(children)
            | Inline::Strong(children)
            | Inline::Strikethrough(children)
            | Inline::Link {
                content: children, ..
            } => collect_image_destinations_inlines(children, out),
            Inline::FootnoteRef { .. } => {}
            Inline::Text(_)
            | Inline::Code(_)
            | Inline::Math(_)
            | Inline::DisplayMath(_)
            | Inline::SoftBreak
            | Inline::HardBreak
            | Inline::Html(_) => {}
        }
    }
}

fn auto_pdf_image_path(destination: &str, base_dir: &Path) -> Option<PathBuf> {
    let path_part = destination
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim();
    // Split the URL suffix before decoding, so an encoded '#' remains part
    // of the filename. Apply the same relative-path policy to decoded bytes;
    // percent escapes cannot bypass the scheme or parent-component checks.
    let decoded = source_origins::decode_path(path_part)?;
    if decoded.is_empty()
        || decoded.starts_with("//")
        || decoded.contains('\\')
        || decoded.chars().any(char::is_control)
        || has_uri_scheme(path_part)
        || has_uri_scheme(&decoded)
    {
        return None;
    }
    let relative = Path::new(&decoded);
    if relative.is_absolute() || !has_supported_pdf_image_extension(relative) {
        return None;
    }
    let mut has_normal_component = false;
    for component in relative.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(_) => has_normal_component = true,
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    has_normal_component.then(|| base_dir.join(relative))
}

fn has_uri_scheme(value: &str) -> bool {
    let first_path_part = value
        .split(['/', '\\', '?', '#'])
        .next()
        .unwrap_or_default();
    let Some((scheme, _)) = first_path_part.split_once(':') else {
        return false;
    };
    let mut bytes = scheme.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

fn has_supported_pdf_image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "svg" | "jpg" | "jpeg" | "gif"
            )
        })
}

/// Fetch remote http(s) image destinations that no explicit `--pdf-image`
/// mapping or auto-loaded local file already resolved, so hotlinked images
/// render in PDFs just like they do in the HTML preview (GH issue #2).
///
/// Every failure is non-fatal: a warning is reported and the destination
/// degrades to alt text through the renderer's existing unresolved-image
/// path, which keeps offline renders working. The render core itself never
/// performs network I/O — fetched bytes enter it as ordinary caller-supplied
/// assets, and a fixed set of bytes still renders byte-identically.
fn append_remote_image_assets(
    destinations: &[&str],
    assets: &mut Vec<PdfImageAsset>,
    max_bytes: u64,
    timeout_secs: u64,
    json: bool,
) {
    let mut attempted: Vec<&str> = Vec::new();
    for destination in destinations {
        let Some(url) = remote_image_url(destination) else {
            continue;
        };
        if attempted.contains(&url) || assets.iter().any(|asset| asset.destination.trim() == url) {
            continue;
        }
        attempted.push(url);
        match fetch_remote_image(url, max_bytes, timeout_secs) {
            Ok(bytes) => assets.push(PdfImageAsset::new(url, bytes)),
            Err(reason) => report_remote_image_warning(url, &reason, json),
        }
    }
}

fn report_remote_image_warning(url: &str, reason: &str, json: bool) {
    let message = remote_images::warning_message(url, reason);
    if json {
        eprintln!(
            "{{\"ok\":true,\"event\":\"warning\",\"warning\":\"remote_image_fetch_failed\",\"detail\":\"{}\"}}",
            json_escape(&message)
        );
    } else {
        eprintln!("fmd: warning: {message}");
    }
}

pub(crate) fn parse_pdf_image_spec(
    spec: &str,
    destination_hints: &[&str],
) -> std::result::Result<(String, PathBuf), String> {
    let Some((dest, path)) = split_pdf_image_spec(spec, destination_hints) else {
        return Err(format!(
            "invalid --pdf-image {spec:?}; expected MARKDOWN_DEST=PATH, for example --pdf-image images/chart.png=./chart.png"
        ));
    };
    let dest = dest.trim();
    let path = path.trim();
    if dest.is_empty() {
        return Err("invalid --pdf-image: MARKDOWN_DEST must not be blank".to_string());
    }
    if path.is_empty() {
        return Err("invalid --pdf-image: PATH must not be blank".to_string());
    }
    Ok((dest.to_string(), PathBuf::from(path)))
}

fn split_pdf_image_spec<'a>(
    spec: &'a str,
    destination_hints: &[&str],
) -> Option<(&'a str, &'a str)> {
    let mut first_nonblank = None;
    let mut first_existing_path = None;
    for (idx, _) in spec.match_indices('=') {
        let dest = &spec[..idx];
        let path = &spec[idx + 1..];
        let dest = dest.trim();
        let path = path.trim();
        if destination_hints.iter().any(|hint| hint.trim() == dest) {
            return Some((dest, path));
        }
        if dest.is_empty() || path.is_empty() {
            continue;
        }
        if first_nonblank.is_none() {
            first_nonblank = Some((dest, path));
        }
        if first_existing_path.is_none() && std::fs::metadata(path).is_ok() {
            first_existing_path = Some((dest, path));
        }
    }
    first_existing_path
        .or(first_nonblank)
        .or_else(|| spec.rsplit_once('='))
}

fn source_date_epoch() -> std::result::Result<Option<u64>, String> {
    let raw = match std::env::var_os("SOURCE_DATE_EPOCH") {
        Some(raw) => raw,
        None => return Ok(None),
    };
    let Some(raw) = raw.to_str() else {
        return Err(
            "SOURCE_DATE_EPOCH must be UTF-8 decimal seconds since the Unix epoch".to_string(),
        );
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(
            "SOURCE_DATE_EPOCH must be non-negative decimal seconds since the Unix epoch"
                .to_string(),
        );
    }
    trimmed.parse::<u64>().map(Some).map_err(|_| {
        "SOURCE_DATE_EPOCH is too large; expected decimal seconds since the Unix epoch".to_string()
    })
}

/// Compute the output path, or `None` for stdout. Every single format supports
/// explicit `--out -`; HTML/SVG also default to stdout when `--out` is omitted.
/// Combined exports always use sibling files, including interactive companions.
fn out_path(args: &RenderArgs, single: bool, ext: &str) -> Option<PathBuf> {
    if let Some(p) = &args.out {
        if single && is_stdout_path(p) {
            return None;
        }
        if single {
            return Some(p.clone());
        }
        return Some(p.with_extension(ext));
    }
    if single && (ext == "html" || ext == "svg") {
        return None; // stdout
    }
    // Derive from the input filename when no --out was given.
    let stem = if args.input.as_deref() == Some("-") || args.input.is_none() {
        Path::new("document")
    } else {
        Path::new(args.input.as_deref().unwrap_or("document"))
    };
    Some(stem.with_extension(ext))
}

fn out_is_stdout(args: &RenderArgs) -> bool {
    args.out.as_deref().is_some_and(is_stdout_path)
}

fn is_stdout_path(path: &Path) -> bool {
    path == Path::new("-")
}

/// Return the first `output` path that names the same existing on-disk file as
/// `input`, or `None` if writing every output is safe. stdin (`-`) and `--text`
/// (`None`) have no source file to clobber.
fn find_input_overwrite(input: Option<&str>, outputs: &[PathBuf]) -> Option<PathBuf> {
    let input = input.filter(|p| *p != "-")?;
    let input = Path::new(input);
    outputs.iter().find(|out| same_file(input, out)).cloned()
}

/// True iff `a` and `b` name the same existing on-disk file. On Unix this
/// compares the resolved `(device, inode)` pair — which catches hard links,
/// symlinks, `./x` vs `x`, and case-insensitive aliases; elsewhere it compares
/// canonicalized paths. A path that does not exist yet can never be the input we
/// just read, so a missing file compares as "not the same".
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(ca), Ok(cb)) => ca == cb,
            _ => false,
        }
    }
}

fn fail(code: u8, msg: &str) -> ExitCode {
    eprintln!("fmd: {msg}");
    ExitCode::from(code)
}

/// Publish an already-rendered document verbatim, with no newline or status
/// bytes in its stream. Flush explicitly so late output failures retain the
/// same exit-code contract as write failures (including a closed consumer).
fn emit_document_stdout(bytes: &[u8], json: bool) -> std::result::Result<(), ExitCode> {
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(bytes).and_then(|()| stdout.flush()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == IoErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(fail_json(
            74,
            "output_error",
            &format!("writing stdout: {error}"),
            json,
        )),
    }
}

/// Write `text` plus a trailing newline to stdout, returning the process exit
/// code. A broken pipe — the reader closed early, e.g. `fmd capabilities --json
/// | head` — exits cleanly (0) instead of the panic `println!` would raise, so
/// the "stdout is data, exit codes are stable" contract survives piping. Any
/// other write failure is a stdout/write error (74). Equivalent to
/// `println!("{text}")` byte-for-byte on success.
fn emit_stdout(text: &str) -> ExitCode {
    let mut out = std::io::stdout().lock();
    match out
        .write_all(text.as_bytes())
        .and_then(|()| out.write_all(b"\n"))
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == IoErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(74),
    }
}

fn handle_parse_error(err: clap::Error) -> ExitCode {
    let kind = err.kind();
    if err.print().is_err() {
        return fail(74, "writing command-line diagnostics");
    }
    match kind {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => ExitCode::SUCCESS,
        _ => {
            eprintln!(
                "fmd: try `fmd --help`, `fmd capabilities --json`, or `fmd robot-docs guide`."
            );
            ExitCode::from(64)
        }
    }
}

fn fail_json(code: u8, err_code: &str, msg: &str, json: bool) -> ExitCode {
    if json {
        eprintln!(
            "{{\"ok\":false,\"error\":{{\"code\":\"{}\",\"message\":\"{}\"}},\"exit_code\":{}}}",
            json_escape(err_code),
            json_escape(msg),
            code
        );
    } else {
        eprintln!("fmd: {msg}");
    }
    ExitCode::from(code)
}

fn fail_render(err: RenderError, json: bool) -> ExitCode {
    fail_json(70, err.code(), &err.to_string(), json)
}

fn parse_pdf_a_settings(
    style: &RenderStyleArgs,
    target: Target,
    json: bool,
) -> std::result::Result<PdfASettings, ExitCode> {
    if (style.pdf_a.is_some() || style.pdf_a_strict)
        && !matches!(target, Target::Pdf | Target::Both)
    {
        return Err(fail_json(
            64,
            "usage_error",
            "--pdf-a and --pdf-a-strict require --to pdf or --to both",
            json,
        ));
    }
    let mode = match style.pdf_a.as_deref() {
        None => PdfAMode::Off,
        Some(raw) => match PdfAMode::parse(raw) {
            Some(mode) => mode,
            None => {
                return Err(fail_json(
                    64,
                    "usage_error",
                    &format!("unknown --pdf-a {raw:?}; use 2b (PDF/A-2b) or off"),
                    json,
                ));
            }
        },
    };
    if style.pdf_a_strict && !mode.is_a2b() {
        return Err(fail_json(
            64,
            "usage_error",
            "--pdf-a-strict requires --pdf-a 2b",
            json,
        ));
    }
    Ok(PdfASettings {
        mode,
        strict: style.pdf_a_strict,
    })
}

/// Running header/footer from the `--pdf-header-*` / `--pdf-footer-*` flags.
/// `--font-scale` as a typed scale, or the usage error naming valid values.
fn parse_font_scale_arg(
    style: &RenderStyleArgs,
    json: bool,
) -> std::result::Result<Option<FontScale>, ExitCode> {
    parse_font_scale_value(style.font_scale.as_deref(), json)
}

fn parse_font_scale_value(
    value: Option<&str>,
    json: bool,
) -> std::result::Result<Option<FontScale>, ExitCode> {
    let Some(scale_str) = value else {
        return Ok(None);
    };
    FontScale::parse(scale_str).map(Some).ok_or_else(|| {
        fail_json(
            64,
            "usage_error",
            &format!(
                "unknown font scale: '{scale_str}'. Valid choices: 'xs', 'sm', 'compact', 'md', 'normal', 'default', 'lg', 'xl', '2xl', 'huge', percentages like '125%', or numbers like '1.2'"
            ),
            json,
        )
    })
}

/// Merge explicit paper/margins over persistent defaults before any output is
/// rendered. Config geometry is harmless for non-PDF output, while explicit
/// PDF-only flags must not silently succeed on a different target.
fn apply_pdf_page_style(
    style: &RenderStyleArgs,
    target: Target,
    config: &FmdConfig,
    theme: &mut Theme,
    json: bool,
) -> std::result::Result<pdf_spacing::ResolvedPdfSpacing, ExitCode> {
    if style.fit_to_pages == Some(0) {
        return Err(fail_json(
            64,
            "invalid_page_budget",
            "--fit-to-pages must be at least 1",
            json,
        ));
    }
    let margins = [
        style.margin_top_pt,
        style.margin_right_pt,
        style.margin_bottom_pt,
        style.margin_left_pt,
    ];
    if !matches!(target, Target::Pdf | Target::Both) {
        if style.page_size.is_some()
            || margins.iter().any(Option::is_some)
            || style.pdf_baseline_grid_pt.is_some()
            || style.pdf_strict_pagination.is_some()
            || style.pdf_footnote_backlinks.is_some()
            || style.pdf_split_footnotes.is_some()
            || style.spacing.is_explicit()
            || style.fit_to_pages.is_some()
        {
            return Err(fail_json(
                64,
                "unsupported_target_option",
                "page size, margins, --pdf-baseline-grid-pt, --pdf-strict-pagination, --pdf-footnote-backlinks, --pdf-split-footnotes, --pdf-theme-spacing, PDF leading/padding and --fit-to-pages require --to pdf or --to both",
                json,
            ));
        }
        return Ok(pdf_spacing::ResolvedPdfSpacing::default());
    }
    crate::config::page::configure(
        theme,
        style.page_size.as_deref().or(config.page_size.as_deref()),
        margins,
    )
    .map_err(|message| fail_json(64, "invalid_page", &message, json))?;
    crate::config::page::configure_baseline_grid(
        theme,
        style.pdf_baseline_grid_pt,
        config.render.pdf_baseline_grid_pt.as_deref(),
        style.fit_to_pages,
    )
    .map_err(|error| fail_json(64, error.code(), &error.to_string(), json))?;
    style
        .spacing
        .resolve(&config.render)
        .map_err(|message| fail_json(64, "invalid_theme_spacing", &message, json))
}

/// Fills render style settings the command line left unset from the native
/// config. Boolean switches can only be turned on here; `--no-config` gives a
/// config-free run. `lang`/`toc`/`toc_depth` rank below document
/// frontmatter, so callers that read frontmatter merge those themselves.
fn apply_config_render_defaults(
    style: &mut RenderStyleArgs,
    defaults: &crate::config::RenderDefaults,
) {
    if style.profile.is_none() {
        style.profile = defaults.profile.map(|profile| profile.as_str().to_string());
    }
    if style.font_scale.is_none() {
        style.font_scale.clone_from(&defaults.font_scale);
    }
    if style.html_font_format.is_none() {
        style.html_font_format = defaults
            .html_font_format
            .as_deref()
            .and_then(|value| HtmlFontFormatArg::from_str(value, true).ok());
    }
    if style.font_embedding.is_none() {
        style.font_embedding = defaults
            .font_embedding
            .as_deref()
            .and_then(|value| FontEmbeddingArg::from_str(value, true).ok());
    }
    if style.microtype.is_none() {
        style.microtype = defaults
            .microtype
            .as_deref()
            .and_then(|value| MicrotypeArg::from_str(value, true).ok());
    }
    if style.microtype_expansion.is_none() {
        style.microtype_expansion = defaults.microtype_expansion;
    }
    style.running.pdf_page_numbers |= defaults.pdf_page_numbers.unwrap_or(false);
    style.typography_homogeneous |= defaults.typography_homogeneous.unwrap_or(false);
    style.typography_antiriver |= defaults.typography_antiriver.unwrap_or(false);
    if style.pdf_ragged_right.is_none() {
        style.pdf_ragged_right = defaults.pdf_ragged_right;
    }
    if style.smart_punctuation.is_none() {
        style.smart_punctuation = defaults.smart_punctuation;
    }
    style.typography_pareto |= defaults.typography_pareto.unwrap_or(false);
    style.pdf_optimal_pagination |= defaults.pdf_optimal_pagination.unwrap_or(false);
}

/// `--profile` as a typed profile, or the usage error naming valid values.
fn parse_profile_arg(
    style: &RenderStyleArgs,
    json: bool,
) -> std::result::Result<Option<crate::Profile>, ExitCode> {
    parse_profile_value(style.profile.as_deref(), json)
}

fn parse_profile_value(
    value: Option<&str>,
    json: bool,
) -> std::result::Result<Option<crate::Profile>, ExitCode> {
    let Some(prof_str) = value else {
        return Ok(None);
    };
    crate::Profile::parse(prof_str).map(Some).ok_or_else(|| {
        fail_json(
            64,
            "usage_error",
            &format!(
                "unknown markdown authoring profile: '{prof_str}'. Valid choices: 'commonmark-gfm', 'gfm-plus'"
            ),
            json,
        )
    })
}

/// Select one grammar before native analysis reads or expands any source.
/// Keep the same config snapshot for diff presentation as for its ASTs.
fn load_profile_config(
    value: Option<&str>,
    no_config: bool,
    json: bool,
) -> std::result::Result<(FmdConfig, Option<crate::Profile>), ExitCode> {
    let explicit = parse_profile_value(value, json)?;
    let config = load_config(no_config).map_err(|error| {
        fail_json(
            66,
            "config_error",
            &format!("reading config: {error}"),
            json,
        )
    })?;
    let profile = explicit.or(config.render.profile);
    Ok((config, profile))
}

fn pdf_running_content(style: &PdfRunningArgs) -> crate::PdfRunningContent {
    crate::PdfRunningContent {
        header: crate::PdfRunningBand {
            left: style.pdf_header_left.clone(),
            center: style.pdf_header_center.clone(),
            right: style.pdf_header_right.clone(),
            rule: style.pdf_header_rule,
            image: style
                .pdf_header_image
                .as_ref()
                .map(|dest| crate::PdfRunningImage {
                    dest: dest.clone(),
                    position: style.pdf_header_image_position.unwrap_or_default().into(),
                    height_pt: style.pdf_header_image_height_pt,
                }),
        },
        footer: crate::PdfRunningBand {
            left: style.pdf_footer_left.clone(),
            center: style.pdf_footer_center.clone(),
            right: style.pdf_footer_right.clone(),
            rule: style.pdf_footer_rule,
            image: style
                .pdf_footer_image
                .as_ref()
                .map(|dest| crate::PdfRunningImage {
                    dest: dest.clone(),
                    position: style.pdf_footer_image_position.unwrap_or_default().into(),
                    height_pt: style.pdf_footer_image_height_pt,
                }),
        },
        skip_first_page: style.pdf_running_skip_first,
    }
}

fn parse_running_image_destination(value: &str) -> std::result::Result<String, String> {
    let destination = value.trim();
    if destination.is_empty() {
        Err(
            "image destination must not be blank; supply its bytes with --pdf-image DEST=PATH"
                .into(),
        )
    } else {
        Ok(destination.to_owned())
    }
}

fn running_image_destinations(style: &PdfRunningArgs) -> Vec<&str> {
    [
        style.pdf_header_image.as_deref(),
        style.pdf_footer_image.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Reject explicit PDF branding before reading source files or starting a
/// watcher; the existing text-only running controls keep their prior behavior.
fn validate_running_image_target(
    style: &RenderStyleArgs,
    target: Target,
    json: bool,
) -> std::result::Result<(), ExitCode> {
    let style = &style.running;
    let requested = style.pdf_header_image.is_some()
        || style.pdf_footer_image.is_some()
        || style.pdf_header_image_position.is_some()
        || style.pdf_footer_image_position.is_some()
        || style.pdf_header_image_height_pt.is_some()
        || style.pdf_footer_image_height_pt.is_some();
    if requested && !matches!(target, Target::Pdf | Target::Both) {
        Err(fail_json(
            64,
            "unsupported_target_option",
            "PDF running image options require --to pdf or --to both; supply image bytes with --pdf-image DEST=PATH",
            json,
        ))
    } else {
        Ok(())
    }
}

fn render_pdf_with_pdfa(
    doc: &Document,
    opts: &PdfOptions,
    settings: PdfASettings,
    json: bool,
) -> std::result::Result<PdfRenderOutput, ExitCode> {
    report_pdf_a(settings, json);
    let rendered =
        render_pdf_document_with_diagnostics(doc, opts, settings, PdfEmitOptions::default())
            .map_err(|e| fail_render(e, json))?;
    page_budget::check(&rendered.bytes, opts.fit_to_pages)
        .map_err(|error| fail_json(70, error.code, &error.message, json))?;
    Ok(rendered)
}

fn report_pdf_a(settings: PdfASettings, json: bool) {
    if json && settings.mode.is_a2b() {
        eprintln!(
            "{{\"ok\":true,\"event\":\"pdf_a\",\"profile\":\"{}\",\"strict\":{}}}",
            settings.mode.as_str(),
            settings.strict
        );
    }
}

/// Print non-fatal PDF render warnings (degraded content that would otherwise be
/// dropped silently) so they are never invisible. In `--json` mode each warning
/// is its own JSONL object before the `wrote` envelope; otherwise a plain line.
fn report_pdf_warnings(warnings: &[RenderWarning], json: bool) {
    for warning in warnings {
        if json {
            eprintln!(
                "{{\"ok\":true,\"event\":\"warning\",\"warning\":\"{}\",\"detail\":\"{}\"}}",
                warning.code(),
                json_escape(&warning.message())
            );
        } else {
            eprintln!("fmd: warning: {}", warning.message());
        }
    }
}

fn report_write(kind: &str, path: &Path, bytes: usize, json: bool) {
    if json {
        eprintln!(
            "{{\"ok\":true,\"event\":\"wrote\",\"format\":\"{}\",\"path\":\"{}\",\"bytes\":{}}}",
            kind,
            json_escape(&path.display().to_string()),
            bytes
        );
    } else {
        eprintln!("fmd: wrote {} ({} bytes)", path.display(), bytes);
    }
}

fn run_doctor(args: DoctorArgs, global_json: bool) -> ExitCode {
    match args.command {
        None => run_doctor_health(global_json || args.json),
        Some(DoctorCommand::Fonts(fonts)) => run_doctor_fonts(fonts, global_json || args.json),
    }
}

fn run_doctor_fonts(args: DoctorFontsArgs, parent_json: bool) -> ExitCode {
    let json = parent_json || args.json;
    if args.corpus.as_os_str().is_empty() {
        return fail_json(
            64,
            "usage_error",
            "fmd doctor fonts requires --corpus <dir-or-file>",
            json,
        );
    }
    let paths = match font_coverage::expand_corpus(&args.corpus) {
        Ok(p) => p,
        Err(e) => return fail_json(66, "input_error", &e, json),
    };
    if json {
        eprintln!(
            "{{\"ok\":true,\"event\":\"doctor_fonts\",\"phase\":\"scan\",\"files\":{},\"corpus\":\"{}\"}}",
            paths.len(),
            json_escape(&args.corpus.display().to_string())
        );
    }
    let report = match font_coverage::audit_files(&paths) {
        Ok(r) => r,
        Err(e) => return fail_json(66, "input_error", &e, json),
    };
    let out = if json {
        report.to_json()
    } else {
        report.to_human()
    };
    let status = emit_stdout(&out);
    if status != ExitCode::SUCCESS {
        return status;
    }
    if font_coverage::report_has_gaps(&report) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn run_doctor_health(json: bool) -> ExitCode {
    let out = if json {
        format!(
            "{{\"ok\":true,\"tool\":\"fmd\",\"version\":\"{}\",\"engine\":{{\"html\":\"available\",\"pdf\":\"available_v0_embedded_subset_fonts\",\"syntax_highlighting\":\"available\",\"wasm_core\":\"no-default-features\"}},\"theme_model\":{{\"status\":\"structured_v1\",\"default\":{}}},\"dependency_posture\":{{\"core\":\"std-only\",\"cli\":\"clap\"}},\"license\":\"LicenseRef-MIT-OpenAI-Anthropic-Rider\"}}",
            env!("CARGO_PKG_VERSION"),
            Theme::default().to_config_json()
        )
    } else {
        [
            "fmd doctor",
            "  html: available",
            "  pdf: available v0 (embedded subset fonts, deterministic writer, hyphenation)",
            "  syntax highlighting: available for common documentation languages",
            "  theme model: structured v1",
            "  core dependencies: std-only",
            "  cli dependency: clap",
            "  wasm posture: core builds with --no-default-features",
            "  license: MIT with OpenAI/Anthropic rider",
        ]
        .join("\n")
    };
    emit_stdout(&out)
}

/// Analysis expands only when requested. Keep the inputs captured by the
/// shared native preparer so a diff publication cannot replace an include.
fn prepare_analysis_source(
    source: String,
    input: &Path,
    expand_includes: bool,
    max_bytes: u64,
    profile: Option<crate::Profile>,
    json: bool,
) -> Result<verify_sources::PreparedSource, ExitCode> {
    if expand_includes {
        return verify_sources::prepare(source, input, max_bytes, profile)
            .map_err(|(code, kind, message)| fail_json(code, kind, &message, json));
    }
    let mut inputs = protected_paths::ProtectedInputs::default();
    if input != Path::new("-") {
        inputs.insert(input);
    }
    Ok(verify_sources::PreparedSource {
        text: source,
        expanded: false,
        inputs,
    })
}

fn run_stats(args: StatsArgs, global_json: bool, no_config: bool) -> ExitCode {
    let json = args.json || global_json;
    let (_, profile) = match load_profile_config(args.profile.as_deref(), no_config, json) {
        Ok(configured) => configured,
        Err(code) => return code,
    };
    let input_path = args.input.display().to_string();
    let md = match read_input(
        if args.text.is_some() {
            None
        } else {
            Some(&input_path)
        },
        args.text.as_deref(),
        args.max_input_bytes,
    ) {
        Ok(s) => s,
        Err(e) => {
            return fail_json(
                66,
                "input_error",
                &format!("reading input {}: {e}", args.input.display()),
                json,
            );
        }
    };
    let source_path = if args.text.is_some() {
        // --text never grants a filesystem base, even with a positional path.
        Path::new("-")
    } else {
        &args.input
    };
    let prepared = match prepare_analysis_source(
        md,
        source_path,
        args.expand_includes,
        args.max_input_bytes,
        profile,
        json,
    ) {
        Ok(prepared) => prepared,
        Err(code) => return code,
    };
    let md = prepared.text;
    let doc = crate::parse_markdown_with_profile(&md, profile);
    // Explicit analysis follows publication semantics. Keep the omitted
    // profile's historical report, including ordinary page-break comments.
    let doc = if profile.is_some() {
        crate::apply_profile(&doc, profile)
    } else {
        std::borrow::Cow::Borrowed(&doc)
    };
    let stats = crate::doc_stats::compute_doc_stats(&md, &doc);
    if json {
        emit_stdout(&stats.to_json())
    } else {
        emit_stdout(&stats.to_human_report())
    }
}

fn run_diff(args: DiffArgs, global_json: bool, no_config: bool) -> ExitCode {
    let json = args.json || global_json;
    let (config, profile) = match load_profile_config(args.profile.as_deref(), no_config, json) {
        Ok(configured) => configured,
        Err(code) => return code,
    };
    let old_path = args.old_file.display().to_string();
    let new_path = args.new_file.display().to_string();

    let old_md = match read_input(Some(&old_path), None, args.max_input_bytes) {
        Ok(s) => s,
        Err(e) => {
            return fail_json(66, "input_error", &format!("reading {old_path}: {e}"), json);
        }
    };
    let new_md = match read_input(Some(&new_path), None, args.max_input_bytes) {
        Ok(s) => s,
        Err(e) => {
            return fail_json(66, "input_error", &format!("reading {new_path}: {e}"), json);
        }
    };

    let old = match prepare_analysis_source(
        old_md,
        &args.old_file,
        args.expand_includes,
        args.max_input_bytes,
        profile,
        json,
    ) {
        Ok(prepared) => prepared,
        Err(code) => return code,
    };
    let new = match prepare_analysis_source(
        new_md,
        &args.new_file,
        args.expand_includes,
        args.max_input_bytes,
        profile,
        json,
    ) {
        Ok(prepared) => prepared,
        Err(code) => return code,
    };

    let doc_a = crate::parse_markdown_with_profile(&old.text, profile);
    let doc_b = crate::parse_markdown_with_profile(&new.text, profile);
    // Compare the same authored structure that publication sees, without
    // rewriting either input or changing the legacy omitted-profile diff.
    let doc_a = if profile.is_some() {
        crate::apply_profile(&doc_a, profile)
    } else {
        std::borrow::Cow::Borrowed(&doc_a)
    };
    let doc_b = if profile.is_some() {
        crate::apply_profile(&doc_b, profile)
    } else {
        std::borrow::Cow::Borrowed(&doc_b)
    };
    let diff = crate::diff::compute_diff(&doc_a, &doc_b, &old_path, &new_path);

    if json {
        return emit_stdout(&diff.to_json());
    }

    // A diff report is a publication, never an in-place edit of either
    // revision or a consulted include. Match render/batch admission, including
    // aliases and the active configuration that supplies the report's theme.
    if let Some(output) = args.out.as_deref().filter(|path| !is_stdout_path(path)) {
        let mut protected = protected_paths::ProtectedInputs::default();
        if !no_config {
            protected.insert(&config_path());
        }
        if let Some(source) = old
            .inputs
            .source_for(output)
            .or_else(|| new.inputs.source_for(output))
            .or_else(|| protected.source_for(output))
        {
            return fail(
                64,
                &format!(
                    "refusing to overwrite diff input {} with output {}; write to a different --out path",
                    source.display(),
                    output.display(),
                ),
            );
        }
    }

    let theme = config.to_theme();

    let html_out = diff.to_html_with_options(&HtmlOptions {
        theme,
        profile,
        ..HtmlOptions::default()
    });
    if let Some(out_path) = args.out {
        if out_path.as_os_str() == "-" {
            emit_stdout(&html_out)
        } else {
            match crate::file_write::write_outputs_staged(&[crate::file_write::OutputFile {
                path: &out_path,
                bytes: html_out.as_bytes(),
            }]) {
                Ok(()) => {
                    eprintln!("fmd: wrote diff HTML -> {}", out_path.display());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(
                    73,
                    &format!("writing diff HTML to {}: {}", e.path.display(), e.source),
                ),
            }
        }
    } else {
        emit_stdout(&html_out)
    }
}

fn print_capabilities() -> ExitCode {
    emit_stdout(&format!(
        "{{\"tool\":\"fmd\",\"version\":\"{}\",\"contract_version\":\"0.1.0\",\"commands\":[{{\"name\":\"render\",\"examples\":[\"fmd README.md\",\"fmd - < README.md\",\"fmd --text '# Hello' --out hello.html\",\"fmd --text '# Hello' --out - > hello.html\",\"fmd render README.md --to both --out README.html\",\"fmd README.md --to pdf --out README.pdf\",\"fmd README.md --to pdf --pdf-line-numbers --out README.pdf\",\"fmd README.md --to pdf --microtype expansion --out README.pdf\",\"fmd README.md --to pdf --typography-homogeneous --out README.pdf\",\"fmd README.md --to pdf --typography-antiriver --out README.pdf\",\"fmd README.md --to pdf --pdf-optimal-pagination --out README.pdf\",\"fmd README.md --to pdf --typography-pareto --out README.pdf\",\"fmd README.md --to pdf --pdf-image images/chart.png=./chart.png --out README.pdf\",\"fmd README.md --to pdf --pdf-font body-regular=./Var.ttf --pdf-font-weight 650 --out README.pdf\",\"fmd README.md --to pdf --pdf-a 2b --out README.pdf\",\"fmd README.md --to pdf --title 'Quarterly Memo' --author 'FMD' --out README.pdf\",\"SOURCE_DATE_EPOCH=1700000000 fmd README.md --to pdf --out README.pdf\",\"fmd --max-input-bytes 1048576 README.md --out README.html\"]}},{{\"name\":\"diff\",\"examples\":[\"fmd diff v1.md v2.md\",\"fmd diff v1.md v2.md --out diff.html\",\"fmd diff v1.md v2.md --json\",\"fmd diff before/main.md after/main.md --expand-includes --json\"]}},{{\"name\":\"stats\",\"examples\":[\"fmd stats README.md\",\"fmd stats README.md --json\",\"fmd stats --text '# Hello' --json\",\"fmd stats - < README.md\",\"fmd stats manual.md --expand-includes --json\"]}},{{\"name\":\"book\",\"examples\":[\"fmd book ./docs --out-dir ./site\",\"fmd book ./docs --to pdf --out-dir ./dist\",\"fmd book ./docs --to all --out-dir ./dist\",\"fmd book ./docs --check-pdf --json\",\"fmd book ./docs --json\"]}},{{\"name\":\"config\",\"examples\":[\"fmd config show --json\",\"fmd config set font serif --json\",\"fmd --no-config README.md --out README.html\"]}},{{\"name\":\"capabilities\",\"examples\":[\"fmd capabilities --json\"]}},{{\"name\":\"robot-docs guide\",\"examples\":[\"fmd robot-docs guide\"]}},{{\"name\":\"doctor\",\"examples\":[\"fmd doctor --json\",\"fmd doctor fonts --corpus ./docs --json\"]}},{{\"name\":\"verify\",\"examples\":[\"fmd verify doc.md --json\",\"fmd verify doc.md --a11y\"]}},{{\"name\":\"watch\",\"examples\":[\"fmd watch README.md --out README.html\",\"fmd watch README.md --out README.html --serve\",\"fmd watch README.md --out README.html --serve --measure 21\",\"fmd watch README.md --to pdf --out README.pdf --interval 300\"]}},{{\"name\":\"--robot-triage\",\"examples\":[\"fmd --robot-triage\"]}}],\"outputs\":[\"html\",\"pdf\",\"both\",\"epub\",\"svg\",\"interactive-html\"],\"theme_model\":{{\"status\":\"structured_v1\",\"default\":{}}},\"exit_codes\":{{\"0\":\"success\",\"64\":\"usage error\",\"65\":\"book verification findings\",\"66\":\"input error\",\"70\":\"render unavailable or failed\",\"73\":\"output file error\",\"74\":\"stdout/write error\"}},\"features\":{{\"book_pdf_verification\":\"available_configured_publication_report\",\"html\":\"available\",\"pdf\":\"available_v0_embedded_subset_fonts\",\"fit_to_pages\":\"available_binary_search_solver\",\"interactive_html\":\"available_self_hosting_single_file\",\"gfm_plus\":\"available\",\"definition_lists\":\"available\",\"raw_text\":\"available\",\"stdin\":\"available\",\"html_stdout_dash\":\"available\",\"pdf_stdout_dash\":\"available\",\"epub_stdout_dash\":\"available\",\"pdf_default_output_path\":\"available_derived_from_input_stem\",\"custom_css\":\"available\",\"native_config\":\"available\",\"no_config\":\"available\",\"input_size_limit\":\"available\",\"html_image_assets\":\"available_local_png_svg_data_uri\",\"embed_remote_images\":\"available_optin_html_epub_book_shared_snapshot\",\"pdf_image_assets\":\"available_png_svg_v0\",\"font_sans_serif_toggle\":\"available\",\"html_font_format\":\"available_ttf_woff1_woff2_default_woff1\",\"font_embedding\":\"available_html_epub_subset_full_default_subset\",\"host_font_assets\":\"available\",\"variable_font_weight\":\"available\",\"pdf_a_2b\":\"available\",\"shared_theme_model\":\"structured_v1\",\"syntax_highlighting\":\"available\",\"pdf_page_geometry\":\"available_named_and_custom_points\",\"pdf_baseline_grid\":\"available_optin_body_grid_points\",\"pdf_footnote_backlinks\":\"available_optin_first_citation\",\"pdf_split_footnotes\":\"available_optin_block_continuation_exact_with_grid\",\"pdf_theme_spacing\":\"available_optin_shared_theme\",\"pdf_code_line_numbers\":\"available\",\"pdf_metadata\":\"available\",\"pdf_running_content\":\"available_text_and_images_v1\",\"source_date_epoch_pdf\":\"available\",\"tagged_pdf\":\"available_hierarchical_accessible\",\"font_subsetting_pdf\":\"available\",\"embedded_subset_fonts_pdf\":\"available\",\"gpos_kerning_pdf\":\"available_focused\",\"gsub_ligatures_pdf\":\"available_focused\",\"knuth_plass_pdf\":\"available\",\"hyphenation_pdf\":\"available_discretionary_body_paragraphs\",\"pdf_justification\":\"available_body_paragraphs\",\"page_builder_pdf\":\"available_v0_keep_widow\",\"stream_compression_pdf\":\"available\",\"robot_triage\":\"available\",\"microtype_pdf\":\"available_optin_protrusion_expansion\",\"optimal_pagination_pdf\":\"available_optin_plass_dp\",\"strict_pagination_pdf\":\"available_optin_exact_or_error\",\"epub_output\":\"available_epub3_one_chapter\",\"search_index\":\"available_fmd-search-index-v1\",\"svg_output\":\"available_vector_glyphs_as_paths\",\"watch\":\"available_poll_hash_debounce_loopback_preview\",\"wasm_core\":\"no-default-features available\",\"wasm_browser_package\":\"available_published\",\"commonmark_spec\":\"0.31.2_ratcheted_min_589_of_652_normalized\"}},\"pdf_running_content\":{{\"slots\":[\"header.left\",\"header.center\",\"header.right\",\"footer.left\",\"footer.center\",\"footer.right\"],\"tokens\":[\"page\",\"pages\",\"title\",\"chapter\",\"section\",\"author\",\"date\"],\"date_source\":\"SOURCE_DATE_EPOCH_or_metadata_epoch_seconds_never_clock\",\"page_numbers_sugar\":true,\"skip_first_page\":true,\"rules\":true,\"overflow\":\"ellipsis\",\"margin_overflow\":\"error\",\"images\":true,\"image_positions\":[\"left\",\"right\"],\"section_titles\":true,\"html_templates\":false}}}}",
        env!("CARGO_PKG_VERSION"),
        Theme::default().to_config_json()
    ))
}

fn print_robot_triage() -> ExitCode {
    emit_stdout(&format!(
        "{{\"ok\":true,\"tool\":\"fmd\",\"version\":\"{}\",\"contract_version\":\"0.1.0\",\"quick_ref\":[\"fmd README.md --out README.html\",\"fmd README.md --to pdf --out README.pdf\",\"fmd --text '# Hello' --out hello.html\",\"fmd --text '# Hello' --out - > hello.html\",\"fmd config show --json\",\"fmd capabilities --json\",\"fmd doctor --json\"],\"health\":{{\"html\":\"available\",\"pdf\":\"available_v0_embedded_subset_fonts\",\"syntax_highlighting\":\"available\",\"theme_model\":\"structured_v1\",\"native_config\":\"available\",\"wasm_core\":\"no-default-features\"}},\"recommended_next_actions\":[{{\"command\":\"fmd capabilities --json\",\"reason\":\"discover the stable command and exit-code contract\"}},{{\"command\":\"fmd config show --json\",\"reason\":\"inspect native defaults without reading external docs\"}},{{\"command\":\"fmd robot-docs guide\",\"reason\":\"read the in-tool agent guide\"}},{{\"command\":\"fmd README.md --out README.html --json\",\"reason\":\"render HTML and receive machine-readable write status on stderr\"}},{{\"command\":\"fmd README.md --to pdf --out README.pdf --json\",\"reason\":\"render the current embedded-font PDF v0 and receive machine-readable write status on stderr\"}}]}}",
        env!("CARGO_PKG_VERSION")
    ))
}

fn print_robot_docs() -> ExitCode {
    emit_stdout(
        "fmd agent guide\n\nCanonical commands:\n  fmd README.md --out README.html\n  fmd README.md --interactive-html --out README.html\n  fmd README.md --to pdf --out README.pdf\n  fmd README.md --to pdf --out - > README.pdf\n  fmd - --to epub --out - < README.md > README.epub\n  fmd README.md --font-scale lg --out README.html\n  fmd README.md --to pdf --font-scale 125% --out README.pdf\n  fmd README.md --to pdf --fit-to-pages 1 --out README.pdf\n  fmd diff v1.md v2.md --out diff.html\n  fmd stats README.md --json\n  fmd README.md --toc --out README.html\n  fmd README.md --to pdf --toc --toc-depth 2 --out README.pdf\n  fmd README.md --to pdf --pdf-line-numbers --out README.pdf\n  fmd README.md --to pdf --pdf-header-right '{title}' --pdf-footer-center '{page} / {pages}' --pdf-footer-rule --out README.pdf\n  fmd README.md --to pdf --pdf-image brand=./logo.svg --pdf-header-image brand --pdf-header-image-height-pt 18 --pdf-footer-center '{page} / {pages}' --out README.pdf\n  fmd README.md --to pdf --pdf-image images/chart.png=./chart.png --out README.pdf\n  fmd README.md --to pdf --pdf-font body-regular=./Var.ttf --pdf-font-weight 650 --out README.pdf\n  fmd README.md --to pdf --pdf-a 2b --out README.pdf\n  fmd README.md --to epub --out README.epub\n  fmd README.md --embed-remote-images --out portable.html\n  fmd book chapters --to epub --embed-remote-images --out book.epub\n  fmd book chapters --to all --out-dir dist\n  fmd README.md --to svg --out README.svg\n  fmd README.md --to pdf --microtype protrusion --typography-homogeneous --pdf-optimal-pagination --out README.pdf\n  fmd batch docs/ --to both --toc --out-dir out/\n  fmd README.md --to pdf --title 'Quarterly Memo' --author 'FMD' --out README.pdf\n  SOURCE_DATE_EPOCH=1700000000 fmd README.md --to pdf --out README.pdf\n  fmd --max-input-bytes 1048576 README.md --out README.html\n  fmd - --out stdin.html < README.md\n  fmd --text '# Hello' --out hello.html\n  fmd --text '# Hello' --out - > hello.html\n  fmd render README.md --to both --out README.html\n  fmd --allow-html trusted.md --out trusted.html\n  fmd --pdf-line-numbers README.md --to pdf --out README.pdf\n  fmd --max-pdf-image-bytes 1048576 README.md --to pdf --out README.pdf\n  fmd --no-remote-images README.md --to pdf --out README.pdf\n  fmd --max-input-bytes 1048576 README.md --out README.html\n  fmd watch README.md --out README.html --serve\n  fmd watch README.md --out README.html --serve --measure 21\n\nDiscovery:\n  fmd capabilities --json   # commands, examples, feature flags, theme, conformance number\n  fmd doctor --json          # subsystem availability, dependency posture, license\n  fmd doctor fonts --corpus ./docs --json\n                             # glyph coverage vs bundled faces + Noto math fallback.\n                             # stdout JSON: scripts/ranges/uncovered/hints.\n                             # exit 0 covered, 1 gaps, 64 usage, 66 input.\n  fmd diff <F1> <F2> --json  # semantic AST diff and change metrics\n  fmd diff before/main.md after/main.md --expand-includes --json\n                             # compare composed revisions under their own source directories.\n  fmd stats [FILE] --json    # word counts, readability scores, outline, and health checks\n  fmd stats manual.md --expand-includes --json\n                             # analyze bounded nested/selected includes; omission reads the original source only.\n  fmd robot-docs guide       # this file\n  fmd --robot-triage         # one-shot JSON envelope: quick-ref + health + next actions\n\nConfig (native, ~/.config/fmd/config by default; --no-config disables):\n  font=sans|serif\n  dark_mode=auto|disabled\n  custom_css=/path/to/stylesheet (or 'none')\n  page_size=letter|a4|a5|legal|tabloid|WIDTHxHEIGHT (points)\n  margin_top_pt, margin_right_pt, margin_bottom_pt, margin_left_pt = non-negative points\n  render defaults (flag > frontmatter > config): lang, toc, toc_depth, font_scale,\n    html_font_format=woff1|woff2|ttf, font_embedding=subset|full,\n    microtype=off|protrusion|full|all|protrusion-only|expansion, microtype_expansion=0..=50 (per mille), pdf_page_numbers,\n    pdf_optimal_pagination, pdf_strict_pagination, pdf_footnote_backlinks, pdf_split_footnotes, pdf_theme_spacing, pdf_ragged_right, smart_punctuation, typography_homogeneous|antiriver|pareto (true/false),\n    pdf_baseline_grid_pt=0 (disabled) or 1..=144 points\n    pdf_line_height=1..=4, pdf_table_cell_padding_x_em=0..=8, pdf_table_cell_padding_y_em=0..=8\n  emoji_strategy=warning|noto_subset|drawn (recorded policy hook; resolves to 'warning'. Native fmd\n    builds bundle a curated monochrome Noto Emoji face, so ~360 common emoji render as real\n    glyphs in PDF/SVG; emoji outside it, and every emoji in core/WASM builds, still warn).\n\nRules for agents:\n  stdout is document data for renders and JSON data for capabilities/doctor/config/robot-triage/stats/diff.\n  `--out -` writes one HTML, SVG, PDF or EPUB document to stdout without a wrapper or trailing newline; --to both requires a real output path. PDF/EPUB still derive filenames when --out is omitted.\n  diagnostics and write confirmations go to stderr.\n  use --json on render when you need machine-readable status events on stderr.\n  --max-input-bytes caps file/stdin/--text ingress before parsing; oversized input exits 66 with no document data on stdout.\n  File-input HTML and PDF renders auto-load relative local PNG/SVG/JPEG/GIF image destinations from the Markdown file's directory; HTML embeds them as data URIs and PDF draws supported assets directly. PDF renders also fetch remote http(s) image destinations at render time via the system curl/wget (per-image --remote-image-timeout-secs, --max-pdf-image-bytes cap); disable with --no-remote-images — failures degrade to alt text with a warning. Use --pdf-image to provide or override an image destination as DEST=PATH for HTML, PDF, SVG or EPUB, including stdin/--text input; repeat it for multiple images. DEST can be an extensionless key or URL. HTML identifies supported PNG/JPEG/GIF/SVG payloads from their bytes, embeds data URIs and preserves the original safe URL for unsupported bytes. GIF animation is preserved in HTML/SVG/EPUB; PDF uses its first frame. Explicit assets override auto-loaded files in combined output; watch rebuilds when a mapped file changes. The core never fetches network images or reads files itself.\n  Use --embed-remote-images to download and embed HTTP(S) image destinations in HTML/EPUB, watch, batch and book publications. Combined output shares one local/remote image snapshot; books fetch each URL once across chapters. Default HTML/EPUB and book preparation stays offline. The flag conflicts with --no-remote-images. Failed downloads report remote_image_fetch_failed and retain the format fallback (HTML URL/alt text, EPUB unavailable-image placeholder).\n  PDF output is available as a compact deterministic v0 with embedded per-document font subsets, real metrics, focused GPOS kerning, GSUB ligatures, Knuth-Plass paragraph layout, deterministic discretionary hyphenation and glue justification for body paragraphs, keep-with-next headings and widow/orphan control in the page builder (opt-in document-wide optimal pagination via --pdf-optimal-pagination), inline and display math, inline images, footnotes at the foot of the page with linked marks (docs/PDF_FOOTNOTES.md), syntax-highlighted wrapped code blocks, optional --pdf-line-numbers, opt-in running header/footer text and decorative images (--pdf-header-left/center/right, --pdf-footer-left/center/right with {page} {pages} {title} {chapter} {section} {author} {date}; --pdf-header-image/--pdf-footer-image DEST select one PNG/JPEG/GIF/SVG from --pdf-image DEST=PATH even if absent from Markdown; image-position left|right defaults left, image-height-pt is an optional positive integer reduced to fit; --pdf-header-rule/--pdf-footer-rule; --pdf-running-skip-first; invalid images or bands that do not fit their margin fail with exit 70), table of contents generation with dot leaders and bookmark alignment (--toc / [[_TOC_]]), local PNG/SVG/JPEG/GIF image assets via auto file-input loading, remote http(s) image fetching (opt-out --no-remote-images), or --pdf-image, PDF metadata via --title/--author/SOURCE_DATE_EPOCH, a hierarchical accessible tagged-PDF structure tree (Document root, per-cell tables with header column scope, nested lists, blockquotes, figures with alt/bbox, links referenced via /OBJR, decoration as /Artifact outside the logical tree), a Noto Sans Math symbol-fallback face for math/arrow glyphs, and a PNG/SVG/JPEG/GIF asset path. still planned: multi-column layout.\n  Use --css <file> for a full custom stylesheet replacement, --font serif for one render, config set font serif for a persistent native default, and --no-config for reproducible config-free runs.\n  Use --font-scale <xs|sm|md|lg|xl|2xl|FLOAT|PERCENT> (alias --type-size) for uniform, anti-aliased typographic scaling across HTML and PDF.\n  Use --page-size <letter|a4|a5|legal|tabloid|WIDTHxHEIGHT> and --margin-top-pt/--margin-right-pt/--margin-bottom-pt/--margin-left-pt for PDF paper and independent margins in render, watch, batch and book. Custom dimensions retain orientation (792x612 is landscape Letter); one point is 1/72 inch. Paper dimensions must be 144..=14400 points; finite nonnegative margins must leave at least 72 points of content width and height. Flags override config independently; omitted sides keep configured values. Explicit geometry requires --to pdf or --to both. Set a persistent paper with fmd config set page_size a4.\n  Use --pdf-baseline-grid-pt <POINTS> for an opt-in body baseline grid in render, watch, batch and book PDF output. Spacing is 1..=144 points rounded to 0.001 point; 0 disables a configured grid. Figures and running margin bands keep their own placement. Grid and page fitting cannot be combined.\n  Use --pdf-footnote-backlinks in render, watch, batch or book PDF output to link note numbers back to their first citation. Default off; =false overrides config.\n  Use --pdf-split-footnotes to continue long text notes across PDF page feet. Supports greedy, optimal and strict pagination with optional baseline grids. Exactness covers body page boundaries under a fixed note policy: a preferred 40% share capped by body space, mandatory fresh first fragments before FIFO pending continuations, and full-page note-only tails. Mandatory first fragments may exceed that share when the whole page fits. Exact pagination keeps hard body and semantic note rules and requires two measured rows in every split note-prose fragment and its remaining tail; whole one-line paragraphs remain legal. Body paragraph alternatives participate in a bounded complete search with continued notes. A refused optional search retains baseline shapes and reports that limitation. Default off; =false overrides pdf_split_footnotes config. Supports prose with inline formulas/images, code, headings, definition lists, tables, lists and quotations. Tables continue at complete rows with repeated headers. Headings keep their complete text, underline and first content row within the same source container. Definition terms stay with the first description row; an oversized mandatory group keeps the complete endnote fallback. Standalone figures and display math remain indivisible within continued notes; oversized objects retain the complete endnote fallback.\n  Use --pdf-theme-spacing in render, watch, batch or book to apply shared theme body leading and per-side table-cell padding to PDF. Set --pdf-line-height (1..=4) or --pdf-table-cell-padding-x-em / --pdf-table-cell-padding-y-em (0..=8) for numeric overrides, also available in verify. Each numeric flag enables spacing and conflicts with --pdf-theme-spacing=false. Config supports pdf_line_height, pdf_table_cell_padding_x_em and pdf_table_cell_padding_y_em; these enable spacing unless pdf_theme_spacing=false is configured. Numeric flags override config per value, and --pdf-theme-spacing=false suppresses inherited numeric defaults. Watch reloads these settings when the config changes. Verify always uses explicit flags.\n  Use --pdf-strict-pagination in render, watch, batch or book to require exact page-boundary planning. This implies optimal pagination and refuses infeasible plans, planner budget exhaustion and invalid plans before writing output. Exit 70 carries a pagination_* code for render/book; watch preserves its last successful output and batch records the render failure. Exactness applies to measured lines and admitted paragraph variants. Use --pdf-strict-pagination=false to override a configured true value.\n  Use --fit-to-pages <N> (alias --target-pages) with a positive PDF page budget. Native render/watch/batch/book check the actual emitted count; page_budget_unmet refuses publication when fitting cannot meet it. Render/book exit 70 before replacing any combined output or writing document bytes to stdout. Watch retains the last successful output; batch records a per-file render failure.\n  Use --interactive-html (alias --self-hosting) to render a self-hosting single-file HTML workspace with live editor, preview, and client-side PDF export.\n  Use fmd book DIR --to all --out-dir DIST to publish the HTML site, PDF and EPUB from one source/resource snapshot. All formats must render and pass publication checks before any output is staged; source collisions or an unmet PDF page budget preserve the previous edition. Optional remote images are fetched once per URL. The default both target continues to produce HTML and PDF only.\n  Use fmd book DIR --check-pdf --json to audit actual PDF pages, positioned text, chapter and note targets through the configured publication writer without writing an edition. Fonts, images, includes, fitting, running content and PDF/A settings follow book publication. Exit 0 is clean; 65 reports PDF/navigation/parser findings; 70 reports rendering or report-limit failure. --max-report-bytes N caps the complete UTF-8 report (default/max 8 MiB); stderr carries input warnings and separate parser diagnostics. Use --check-links for source-only navigation.\n  Use --font-embedding full to preserve complete HTML/EPUB font character maps and shaping tables; subset is the compact default. Also applies to book exports and persistent config.\n  Host TrueType/CFF1 OpenType faces: --pdf-font SLOT=PATH (repeatable; slots body-regular/body-bold/body-italic/body-bold-italic/mono-regular) and --pdf-font-weight WEIGHT or SLOT=WEIGHT (1..=1000). Variable wght faces instance at pin; static faces ignore it with warning font_weight_ignored_static. When body-bold is omitted and body-regular is variable, bold instances from that same file at 700. Flags apply to HTML and PDF.\n\nWarnings are non-fatal. Each surface to stderr (PDF) or a JSON envelope (--json).\n  missing_glyphs: {count, sample} — character(s) had no glyph in the bundled faces.\n  unresolved_image: image dest had no --pdf-image mapping; rendered as alt text.\n  unsupported_image: supplied asset could not be decoded; rendered as alt text.\n  pdf_size_budget: emitted PDF would have exceeded --max-pdf-image-bytes; aborted.\n  font_weight_ignored_static: a static face received --pdf-font-weight; ignored.\n\nVerify (yo83): 0 clean; 1 findings; 2 bad input; 66 usage error; 70 font load failure.\n  Default TTY output is a human caret report; pipes/--json force the JSON schema.\n\nWASM size budget (scripts/check-wasm-package.sh; bg.wasm after wasm-bindgen --target web):\n  tree     raw measured   raw budget   gzip measured  gzip budget  why\n  0.3.2    3,351,808      3,400,000    1,510,214      1,600,000    expanded vector-SVG/PDF\n  0.3.4    3,447,897      3,500,000    1,557,945      1,600,000    Noto math face + JPEG DCTDecode\n  0.3.5    4,019,715      4,200,000    1,798,217      1,850,000    fmd-math+hyphen langs+CJK+gvar+type knobs+page numbers (~+16 KiB Noto regen). Gate prints signed delta vs last ratchet.\n  0.4.1    4,162,426      4,300,000    1,854,075      1,900,000    table of contents + math + CJK fallbacks\n  current  ~7.6 MB        7,900,000    ~3.3 MB        3,400,000    books, EPUB, interactive workspace, typography knobs (gate prints exact numbers)\n\nExit codes: 0 ok; 64 usage; 65 book verification findings; 66 input; 70 render failed (font load, etc.); 73 write error; 74 stdout write error.",
    )
}

fn normalized_args() -> Vec<String> {
    let mut args: Vec<String> = std::env::args().collect();
    if args.len() <= 1 {
        return args;
    }

    let known = [
        "render",
        "capabilities",
        "robot-docs",
        "doctor",
        "verify",
        "watch",
        "config",
        "stats",
        "diff",
        "book",
        // Recognized even without the `batch` feature so it is never rewritten to
        // `render batch ...`; clap then reports a clean "unrecognized subcommand".
        "batch",
        "mcp",
        "help",
    ];
    let global_no_value = ["--json", "--no-color", "--no-config", "--robot-triage"];
    let root_flags = ["--help", "-h", "--version", "-V"];

    let mut i = 1;
    while i < args.len() {
        // Recognize global aliases while choosing the implicit command, but
        // defer rewriting until the option/value boundaries are known.
        let arg = agent_flag_alias(&args[i]).unwrap_or(&args[i]);
        if root_flags.contains(&arg) || known.contains(&arg) {
            break;
        }
        if global_no_value.contains(&arg) {
            i += 1;
            continue;
        }
        args.insert(i, "render".to_string());
        break;
    }
    normalize_agent_typos(&mut args);
    args
}

fn agent_flag_alias(arg: &str) -> Option<&'static str> {
    match arg {
        "--jsno" | "--jsoon" | "--jason" | "--json=true" => Some("--json"),
        "--no-colour" | "--colour=never" | "--color=never" => Some("--no-color"),
        _ => None,
    }
}

fn normalize_agent_typos(args: &mut [String]) {
    if !args
        .iter()
        .skip(1)
        .any(|arg| agent_flag_alias(arg).is_some())
    {
        return;
    }
    // The CLI's own metadata decides which tokens are values. In particular,
    // raw Markdown, titles, paths and configuration values must never be
    // rewritten merely because their bytes happen to resemble a flag alias.
    let mut schema = Cli::command();
    schema.build();
    let mut command = &schema;
    let mut values_left = 0;
    for arg in args.iter_mut().skip(1) {
        if values_left > 0 {
            values_left -= 1;
            continue;
        }
        if arg == "--" {
            break;
        }
        if let Some(alias) = agent_flag_alias(arg) {
            *arg = alias.to_string();
        }
        if let Some(subcommand) = command.get_subcommands().find(|sub| {
            sub.get_name() == arg.as_str()
                || sub.get_all_aliases().any(|alias| alias == arg.as_str())
        }) {
            command = subcommand;
            continue;
        }
        let option = if let Some(long) = arg.strip_prefix("--") {
            // An attached value already has an unambiguous owner. Do not
            // inspect or normalize its contents, or consume the next token.
            if long.contains('=') {
                continue;
            }
            command.get_arguments().find(|option| {
                option.get_long() == Some(long)
                    || option
                        .get_all_aliases()
                        .is_some_and(|aliases| aliases.contains(&long))
            })
        } else if let Some(short) = arg.strip_prefix('-').filter(|short| short.len() == 1) {
            command
                .get_arguments()
                .find(|option| option.get_short().is_some_and(|key| short.starts_with(key)))
        } else {
            None
        };
        if let Some(option) = option.filter(|option| !option.is_require_equals_set()) {
            values_left = option.get_num_args().map_or(0, |range| range.min_values());
        }
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut clean_start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0..=0x1f | 0x7f => " ",
            _ => continue,
        };
        if clean_start < i {
            out.push_str(&s[clean_start..i]);
        }
        out.push_str(esc);
        clean_start = i + 1;
    }
    if clean_start < s.len() {
        out.push_str(&s[clean_start..]);
    }
    out
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod overwrite_guard_tests {
    use super::find_input_overwrite;
    use std::path::PathBuf;

    fn tmp_dir(tag: &str) -> PathBuf {
        let mut d = std::env::temp_dir();
        d.push(format!("fmd_overwrite_test_{}_{tag}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn refuses_when_an_output_equals_the_input() {
        let dir = tmp_dir("same");
        let input = dir.join("doc.md");
        std::fs::write(&input, b"# hi").unwrap();
        let clash = find_input_overwrite(input.to_str(), std::slice::from_ref(&input));
        assert_eq!(clash.as_deref(), Some(input.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn allows_distinct_and_not_yet_existing_output_paths() {
        let dir = tmp_dir("diff");
        let input = dir.join("doc.md");
        std::fs::write(&input, b"# hi").unwrap();
        let html = dir.join("doc.html"); // distinct, exists
        std::fs::write(&html, b"x").unwrap();
        let pdf = dir.join("doc.pdf"); // does not exist yet
        assert!(find_input_overwrite(input.to_str(), &[html, pdf]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_overwrite_through_a_relative_alias() {
        // A `dir/./doc.md` alias resolves to the same file as the input.
        let dir = tmp_dir("alias");
        let input = dir.join("doc.md");
        std::fs::write(&input, b"# hi").unwrap();
        let aliased = dir.join(".").join("doc.md");
        assert!(find_input_overwrite(input.to_str(), &[aliased]).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn detects_overwrite_through_a_hard_link() {
        // A hard link is a distinct path but the SAME file (inode) — writing to
        // it destroys the source, so the guard must catch it (path comparison
        // alone would miss it).
        let dir = tmp_dir("hardlink");
        let input = dir.join("doc.md");
        std::fs::write(&input, b"# hi").unwrap();
        let link = dir.join("alias.md");
        std::fs::hard_link(&input, &link).unwrap();
        assert!(
            find_input_overwrite(input.to_str(), std::slice::from_ref(&link)).is_some(),
            "a hard link to the input must be treated as the same file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stdin_and_text_inputs_have_no_file_to_clobber() {
        let outputs = [PathBuf::from("out.html")];
        assert!(find_input_overwrite(Some("-"), &outputs).is_none()); // stdin
        assert!(find_input_overwrite(None, &outputs).is_none()); // --text
    }

    #[test]
    fn a_nonexistent_input_path_is_never_a_clash() {
        // Exercises the `canonicalize(input)` failure arm: a missing input can't
        // be overwritten, so the guard stays out of the way.
        let outputs = [PathBuf::from("out.html")];
        assert!(find_input_overwrite(Some("/no/such/fmd/input/doc.md"), &outputs).is_none());
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod font_pin_warning_tests {
    use super::font_pin_ignored_static;
    use crate::{FontAssetSlot, FontAssets};

    #[test]
    fn pin_without_host_bytes_is_not_a_static_ignore() {
        let mut assets = FontAssets::default();
        assets
            .set_slot_weight(FontAssetSlot::BodyRegular, 650)
            .unwrap();
        assert!(
            !font_pin_ignored_static(&assets, FontAssetSlot::BodyRegular),
            "no host face: the pin is unused, not ignored on a static face"
        );
    }

    #[test]
    fn static_host_face_is_a_failed_instance() {
        let bytes =
            crate::fonts::body_bytes(crate::FontFamily::Sans, crate::fonts::FontStyle::Regular)
                .to_vec();
        let assets = FontAssets::default()
            .with_slot(FontAssetSlot::BodyRegular, bytes)
            .unwrap()
            .with_slot_weight(FontAssetSlot::BodyRegular, 650)
            .unwrap();
        assert!(
            font_pin_ignored_static(&assets, FontAssetSlot::BodyRegular),
            "bundled Plex is static; a 650 pin must not instance"
        );
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod helper_tests {
    use super::*;

    #[test]
    fn microtype_flag_accepts_exactly_the_shared_mode_names() {
        for name in crate::layout::MicrotypeOptions::MODE_NAMES {
            let arg = MicrotypeArg::from_str(name, true)
                .unwrap_or_else(|error| panic!("--microtype {name}: {error}"));
            assert_eq!(
                crate::layout::MicrotypeOptions::from(arg),
                crate::layout::MicrotypeOptions::from_mode_name(name).unwrap(),
                "{name}"
            );
        }
        assert!(MicrotypeArg::from_str("none", true).is_err());
    }

    #[test]
    fn preview_broadcast_never_holds_client_registry_across_external_work() {
        let clients = Mutex::new(vec![1_u8]);
        for _ in 0..10 {
            retain_watch_clients(&clients, |_| {
                assert!(
                    clients.try_lock().is_ok(),
                    "socket work must run after the client registry is unlocked"
                );
                true
            });
        }
        assert_eq!(
            *clients.lock().unwrap_or_else(|error| error.into_inner()),
            vec![1]
        );
    }

    #[test]
    fn curl_image_fetch_disables_config_before_other_arguments() {
        let args = curl_remote_image_args("https://cdn.example/x.png", "20", "1024", "fmd/test");
        assert_eq!(
            args.first().copied(),
            Some("--disable"),
            "curl only ignores config when --disable is its first argument"
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--proto", "=http,https"])
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--proto-redir", "=http,https"])
        );
        assert_eq!(args.last().copied(), Some("https://cdn.example/x.png"));
    }

    #[test]
    fn wget_https_urls_enable_https_only_to_block_file_redirects() {
        let args = wget_remote_image_args(
            "https://cdn.example/x.png",
            "--timeout=20",
            "--user-agent=fmd/test",
        );
        assert!(args.contains(&"--no-config"));
        assert!(
            args.contains(&"--https-only"),
            "https fetches must refuse file:// redirects: {args:?}"
        );
        assert_eq!(args.last().copied(), Some("https://cdn.example/x.png"));
    }

    #[test]
    fn wget_http_urls_do_not_pass_https_only() {
        let args = wget_remote_image_args(
            "http://cdn.example/x.png",
            "--timeout=20",
            "--user-agent=fmd/test",
        );
        assert!(args.contains(&"--no-config"));
        assert!(
            !args.contains(&"--https-only"),
            "http images must still fetch: {args:?}"
        );
    }

    /// Create a fresh, unique temp directory for one test. Process id plus a
    /// monotonic counter keeps concurrent tests from sharing a directory.
    fn fresh_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("fmd-cli-helper-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn watch_config_synchronization_closes_startup_race_without_resetting_fingerprints() {
        let dir = fresh_dir("watch-config-startup");
        let input = dir.join("doc.md");
        let config = dir.join("config");
        let old_css = dir.join("old.css");
        let current_css = dir.join("current.css");
        let later_css = dir.join("later.css");
        std::fs::write(&input, "# Document\n").unwrap();
        std::fs::write(&old_css, "body { color: red; }").unwrap();
        std::fs::write(&current_css, "body { color: blue; }").unwrap();
        let mut presentation = super::WatchPresentationInputs {
            fixed: Vec::new(),
            config: Some(config.clone()),
            configured_css: Some(old_css.clone()),
            inherit_css: true,
            profile: None,
            inherit_profile: true,
        };

        // The initial config load selected old.css, but a save lands before
        // fingerprint priming. There will be no future config event for it.
        std::fs::write(&config, format!("custom_css={}\n", current_css.display())).unwrap();
        let mut watcher = crate::watch::PollWatcher::new(
            super::collect_watch_paths(&input, &presentation.paths()),
            std::time::Duration::ZERO,
            crate::watch::ManualClock::new(),
        );
        assert!(watcher.paths().contains(&old_css));
        assert!(!watcher.paths().contains(&current_css));
        assert!(presentation.synchronize());
        watcher.replace_paths(super::collect_watch_paths(&input, &presentation.paths()));
        assert!(!watcher.paths().contains(&old_css));
        assert!(watcher.paths().contains(&current_css));
        assert!(watcher.poll().is_empty());
        std::fs::write(&current_css, "body { color: green; }").unwrap();
        assert!(watcher.poll().iter().any(|event| event.path == current_css));

        // A later save is adopted too, but replacing presentation roots must
        // not re-prime the config and swallow its queued rebuild notification.
        std::fs::write(&config, format!("custom_css={}\n", later_css.display())).unwrap();
        assert!(presentation.synchronize());
        watcher.replace_paths(super::collect_watch_paths(&input, &presentation.paths()));
        assert!(watcher.paths().contains(&later_css));
        assert!(watcher.poll().iter().any(|event| event.path == config));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn non_html_watch_previews_honor_explicit_image_bytes_and_size_limits() {
        let dir = fresh_dir("mapped-preview");
        let input = dir.join("report.md");
        let image = dir.join("override=bytes.dat");
        let out = dir.join("output.pdf");
        let source =
            "# Preview\n\n<img src=\"https://cdn.example.test/image?id=7\" alt=\"Chart\">\n";
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><rect width='10' height='10' fill='blue'/></svg>";
        std::fs::write(&input, source).unwrap();
        std::fs::write(&image, svg).unwrap();
        let mapping = format!("https://cdn.example.test/image?id=7={}", image.display());
        for target in ["pdf", "svg", "epub"] {
            let cli = Cli::try_parse_from([
                "fmd",
                "watch",
                input.to_str().unwrap(),
                "--to",
                target,
                "--out",
                out.to_str().unwrap(),
                "--pdf-image",
                &mapping,
            ])
            .unwrap();
            let Some(Command::Watch(mut args)) = cli.command else {
                panic!("expected watch arguments");
            };
            args.serve = true;
            let (status, html) = render_watched_file(&args, false, true);
            assert_eq!(status, ExitCode::SUCCESS);
            let html = html.unwrap();
            assert!(
                html.contains(&format!(
                    "src=\"data:image/svg+xml;base64,{}\"",
                    crate::html::base64_encode(svg)
                )),
                "{target} preview omitted its explicit asset"
            );
            let previous = std::fs::read(&args.out).unwrap();
            args.style.max_pdf_image_bytes = 4;
            let (status, html) = render_watched_file(&args, false, true);
            assert_eq!(status, ExitCode::from(66));
            assert!(
                html.is_none(),
                "failed asset admission cannot refresh a preview"
            );
            assert_eq!(std::fs::read(&args.out).unwrap(), previous);
        }
    }

    #[test]
    fn watch_publication_keeps_the_exported_snapshot_after_inputs_change() {
        let dir = fresh_dir("preview-snapshot");
        let input = dir.join("report.md");
        for target in ["html", "pdf", "svg", "epub"] {
            let output = dir.join(format!("report.{target}"));
            std::fs::write(&input, "# Captured document\n").unwrap();
            let cli = Cli::try_parse_from([
                "fmd",
                "watch",
                input.to_str().unwrap(),
                "--to",
                target,
                "--out",
                output.to_str().unwrap(),
                "--serve",
            ])
            .unwrap();
            let Some(Command::Watch(args)) = cli.command else {
                panic!("expected watch arguments");
            };
            let (status, html) = render_watched_file(&args, false, true);
            assert_eq!(status, ExitCode::SUCCESS);
            let html = html.unwrap();
            assert!(html.contains("Captured document"));
            // Publication may run after an editor or another process changes
            // the source/output. Neither file grants authority to replace the
            // captured successful render in the live preview.
            std::fs::write(&input, "# Newer unrendered document\n").unwrap();
            std::fs::write(&output, "Externally replaced output\n").unwrap();
            let preview = WatchPreview {
                port: 0,
                html: Arc::new(Mutex::new(String::new())),
                clients: Arc::new(Mutex::new(Vec::new())),
            };
            refresh_watch_preview(&preview, html.clone());
            assert_eq!(*preview.html.lock().unwrap(), html);
        }
    }

    #[test]
    fn fail_prints_to_stderr_and_maps_the_exit_code() {
        assert_eq!(fail(74, "writing help to stdout"), ExitCode::from(74));
    }

    #[test]
    fn fail_render_maps_every_render_error_to_exit_70() {
        let human = fail_render(RenderError::InvalidInput("bad input".to_string()), false);
        assert_eq!(human, ExitCode::from(70));
        let json = fail_render(RenderError::InvalidInput("bad \"input\"".to_string()), true);
        assert_eq!(json, ExitCode::from(70));
    }

    #[test]
    fn json_escape_replaces_bare_control_chars_with_a_space() {
        // \n \r \t get their own escapes; other control chars become a space so
        // the envelope stays valid single-line JSON.
        assert_eq!(json_escape("a\u{1}b"), "a b");
        assert_eq!(json_escape("plain"), "plain");
        assert_eq!(json_escape("q\"w\\e\nr\rt\ty"), "q\\\"w\\\\e\\nr\\rt\\ty");
    }

    #[test]
    fn auto_pdf_image_path_accepts_only_safe_relative_supported_destinations() {
        let base = Path::new("/base");
        // Accepted: relative, PNG/SVG extension, no escape components.
        assert_eq!(
            auto_pdf_image_path("img.png", base),
            Some(PathBuf::from("/base/img.png"))
        );
        assert_eq!(
            auto_pdf_image_path("./img.png", base),
            Some(base.join("./img.png"))
        );
        assert_eq!(
            auto_pdf_image_path("a/b.SVG", base),
            Some(PathBuf::from("/base/a/b.SVG"))
        );
        assert_eq!(
            auto_pdf_image_path("photo.jpg", base),
            Some(PathBuf::from("/base/photo.jpg"))
        );
        assert_eq!(
            auto_pdf_image_path("photo.JPEG", base),
            Some(PathBuf::from("/base/photo.JPEG"))
        );
        assert_eq!(
            auto_pdf_image_path("animation.GIF", base),
            Some(PathBuf::from("/base/animation.GIF"))
        );
        // Query and fragment suffixes are stripped before resolution.
        assert_eq!(
            auto_pdf_image_path("img.png?x=1#f", base),
            Some(PathBuf::from("/base/img.png"))
        );
        assert_eq!(
            auto_pdf_image_path("parts%20%23%E4%B8%AD/plot%2520%23one.svg?x=1#view", base),
            Some(base.join("parts #中/plot%20#one.svg"))
        );
        // Rejected shapes.
        for dest in [
            "",                   // empty
            "   ",                // blank
            "//cdn/x.png",        // protocol-relative
            "a\\b.png",           // backslash path
            "https://e/x.png",    // URI scheme
            "mailto:someone.png", // URI scheme, no slash
            "/abs/x.png",         // absolute
            "x.bmp",              // unsupported extension
            "noext",              // no extension
            "../up.png",          // parent-dir escape
            "a/../up.png",        // embedded parent-dir escape
            "%2e%2e/up.png",      // encoded parent-dir escape
            "a/%2e%2e/up.png",    // encoded embedded parent component
            "%2fabsolute.png",    // encoded absolute path
            "%2f%2fhost/a.png",   // encoded network path
            "%68ttps%3a/x.png",   // encoded scheme
            "nul%00.svg",         // encoded control
            "bad%ZZ.svg",         // malformed encoding
            ".",                  // no file component
        ] {
            assert_eq!(auto_pdf_image_path(dest, base), None, "dest: {dest:?}");
        }
    }

    #[test]
    fn remote_image_url_accepts_only_http_and_https_destinations() {
        assert_eq!(
            remote_image_url("https://cdn.example/x.png"),
            Some("https://cdn.example/x.png")
        );
        assert_eq!(
            remote_image_url("  HTTP://cdn.example/x  "),
            Some("HTTP://cdn.example/x")
        );
        for dest in [
            "",
            "https://",           // scheme only, no host
            "http://",            // scheme only, no host
            "ftp://cdn/x.png",    // non-HTTP scheme
            "file:///etc/passwd", // local scheme must never be fetched
            "//cdn/x.png",        // protocol-relative
            "images/local.png",   // relative local path
            "httpsx://e/x.png",   // near-miss scheme
        ] {
            assert_eq!(remote_image_url(dest), None, "dest: {dest:?}");
        }
    }

    #[test]
    fn has_uri_scheme_matches_scheme_shapes_only() {
        assert!(has_uri_scheme("https://e/x.png"));
        assert!(has_uri_scheme("mailto:x"));
        assert!(has_uri_scheme("a+b-c.d:rest"));
        assert!(!has_uri_scheme("1abc:/x")); // scheme must start alphabetic
        assert!(!has_uri_scheme(":x")); // empty scheme
        assert!(!has_uri_scheme("no-colon/path.png"));
        assert!(!has_uri_scheme("dir/with:colon.png")); // colon after separator
    }

    #[test]
    fn split_pdf_image_spec_prefers_hint_then_existing_path_then_first_split() {
        // A document-destination hint always wins, wherever its `=` sits.
        assert_eq!(split_pdf_image_spec("a=b=c", &["a=b"]), Some(("a=b", "c")));
        assert_eq!(split_pdf_image_spec("a=b=c", &["a"]), Some(("a", "b=c")));
        // Without hints, a split whose PATH names an existing file wins.
        let dir = fresh_dir("spec-existing");
        let file = dir.join("real.png");
        std::fs::write(&file, b"png").unwrap();
        let spec = format!("x=y={}", file.display());
        let (dest, path) = split_pdf_image_spec(&spec, &[]).unwrap();
        assert_eq!(dest, "x=y");
        assert_eq!(path, file.display().to_string());
        // Otherwise the first non-blank split wins.
        assert_eq!(
            split_pdf_image_spec("x=y=nothing-here", &[]),
            Some(("x", "y=nothing-here"))
        );
        // A blank destination is surfaced (and rejected) by the parser.
        let err = parse_pdf_image_spec("=path.png", &[]).unwrap_err();
        assert!(err.contains("MARKDOWN_DEST must not be blank"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_image_destinations_walks_nested_containers_in_document_order() {
        let doc = parse_markdown(
            "# H ![h](h.png)\n\n![p](p.png)\n\n> ![q](q.png)\n\n- ![l](l.png)\n\n\
             | ![t1](t1.png) |\n| --- |\n| ![t2](t2.png) |\n\n\
             *![e](e.png)* **![s](s.png)** ~~![k](k.png)~~ [![n](n.png)](https://x/)\n",
        );
        let mut dests = Vec::new();
        let lowered_doc = crate::safe_html::lower(&doc);
        collect_image_destinations(&lowered_doc.blocks, &mut dests);
        assert_eq!(
            dests,
            vec![
                "h.png", "p.png", "q.png", "l.png", "t1.png", "t2.png", "e.png", "s.png", "k.png",
                "n.png"
            ]
        );
    }

    #[test]
    fn append_auto_image_assets_loads_safe_files_once_and_skips_the_rest() {
        let dir = fresh_dir("auto-assets");
        std::fs::write(dir.join("pic.png"), b"not-a-real-png-but-loaded").unwrap();
        std::fs::create_dir_all(dir.join("imgdir.png")).unwrap();
        let doc = parse_markdown(
            "![a](pic.png)\n\n![dup](pic.png)\n\n![u](https://e/x.png)\n\n\
             ![m](missing.png)\n\n![d](imgdir.png)\n\n![e]()\n",
        );

        let mut assets = Vec::new();
        append_auto_image_assets(&doc, &dir, &mut assets, 1024, "PDF").unwrap();
        assert_eq!(assets.len(), 1, "only pic.png resolves to a loadable file");
        assert_eq!(assets[0].destination, "pic.png");
        assert_eq!(assets[0].bytes, b"not-a-real-png-but-loaded");

        // A base directory that cannot be canonicalized disables auto-loading
        // without failing the render.
        let mut none = Vec::new();
        append_auto_image_assets(
            &doc,
            Path::new("/no/such/fmd/base/dir"),
            &mut none,
            1024,
            "PDF",
        )
        .unwrap();
        assert!(none.is_empty());

        // An over-limit file is an error naming the flag, not a silent skip.
        let mut over = Vec::new();
        let err = append_auto_image_assets(&doc, &dir, &mut over, 1, "PDF").unwrap_err();
        assert!(err.contains("exceeds --max-pdf-image-bytes 1"), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Exit-code contract tests for `run_batch`. These live in-file (not in the
/// integration suite) because the batch feature's coverage pass runs `--lib`
/// only: the `fmd` binary spawned by integration tests is built without
/// `--features batch` there, so binary-spawn tests can never instrument this
/// code. Everything below is hermetic: `no_config` is always true (the
/// developer's real config file is never read) and all I/O stays inside a
/// unique per-test temp directory.
#[cfg(all(test, feature = "batch"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod run_batch_exit_code_tests {
    use super::*;

    /// Create a fresh, unique temp directory for one test.
    fn fresh_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fmd-cli-run-batch-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Baseline batch args: HTML output, automatic sizing, human diagnostics.
    fn args(inputs: Vec<PathBuf>) -> BatchArgs {
        BatchArgs {
            inputs,
            to: Target::Html,
            out_dir: None,
            workers: None,
            batch_mode: BatchModeArg::Interactive,
            mem_budget: None,
            timeout: None,
            max_input_bytes: DEFAULT_MAX_INPUT_BYTES,
            continue_on_error: false,
            font: None,
            css: None,
            json: false,
            style: default_style(),
        }
    }

    /// The render style clap produces when no style flag is given.
    fn default_style() -> RenderStyleArgs {
        #[derive(clap::Parser)]
        struct StyleOnly {
            #[command(flatten)]
            style: RenderStyleArgs,
        }
        <StyleOnly as clap::Parser>::parse_from(["fmd"]).style
    }

    #[test]
    fn workers_zero_is_a_usage_error() {
        let dir = fresh_dir("workers0");
        std::fs::write(dir.join("a.md"), "# A\n").unwrap();
        let mut a = args(vec![dir.join("a.md")]);
        a.workers = Some(0);
        assert_eq!(run_batch(a, false, true), ExitCode::from(64));
        assert!(!dir.join("a.html").exists(), "nothing may render");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn out_dir_dash_is_a_usage_error() {
        let dir = fresh_dir("outdir-dash");
        std::fs::write(dir.join("a.md"), "# A\n").unwrap();
        let mut a = args(vec![dir.join("a.md")]);
        a.out_dir = Some(PathBuf::from("-"));
        assert_eq!(run_batch(a, true, true), ExitCode::from(64));
        assert!(!dir.join("a.html").exists(), "nothing may render");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_style_flags_apply_to_every_batch_output() {
        let dir = fresh_dir("style");
        std::fs::write(dir.join("a.md"), "# A\n\nBody.\n").unwrap();
        std::fs::write(dir.join("b.md"), "# B\n\nBody.\n").unwrap();
        let mut a = args(vec![dir.join("a.md"), dir.join("b.md")]);
        a.style.title = Some("Shared Title".into());
        a.style.lang = Some("de".into());
        assert_eq!(run_batch(a, false, true), ExitCode::SUCCESS);
        for name in ["a.html", "b.html"] {
            let html = std::fs::read_to_string(dir.join(name)).unwrap();
            assert!(html.contains("<title>Shared Title</title>"), "{name}");
            assert!(html.contains("lang=\"de\""), "{name}");
        }
        // Flags batch cannot honor are refused, not silently dropped.
        let mut a = args(vec![dir.join("a.md")]);
        a.style.svg_width_pt = Some(300.0);
        assert_eq!(run_batch(a, false, true), ExitCode::from(64));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_renders_one_epub_and_one_svg_per_input() {
        let dir = fresh_dir("epub-svg");
        std::fs::write(dir.join("a.md"), "# A\n\nBody.\n").unwrap();
        std::fs::write(dir.join("b.md"), "# B\n\nBody.\n").unwrap();
        for (target, ext, magic) in [
            (Target::Epub, "epub", b"PK".as_slice()),
            (Target::Svg, "svg", b"<svg".as_slice()),
        ] {
            let mut a = args(vec![dir.join("a.md"), dir.join("b.md")]);
            a.to = target;
            assert_eq!(run_batch(a, false, true), ExitCode::SUCCESS, "{ext}");
            for name in ["a", "b"] {
                let bytes = std::fs::read(dir.join(format!("{name}.{ext}"))).unwrap();
                let head = &bytes[..bytes.len().min(256)];
                assert!(
                    head.windows(magic.len()).any(|w| w == magic),
                    "{name}.{ext}"
                );
            }
        }
        let mut a = args(vec![dir.join("a.md")]);
        a.to = Target::InteractiveHtml;
        assert_eq!(run_batch(a, false, true), ExitCode::from(64));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_stylesheet_is_an_input_error() {
        let dir = fresh_dir("missing-css");
        std::fs::write(dir.join("a.md"), "# A\n").unwrap();
        let mut a = args(vec![dir.join("a.md")]);
        a.css = Some(dir.join("missing.css"));
        assert_eq!(run_batch(a, false, true), ExitCode::from(66));
        assert!(!dir.join("a.html").exists(), "nothing may render");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn strict_mode_aborts_on_an_unexpandable_input() {
        let dir = fresh_dir("strict-expand");
        let a = args(vec![dir.join("nope.md")]);
        assert_eq!(run_batch(a, false, true), ExitCode::from(66));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expanding_to_no_inputs_is_an_input_error() {
        // A directory with no Markdown files expands to nothing.
        let dir = fresh_dir("empty-expand");
        let a = args(vec![dir.clone()]);
        assert_eq!(run_batch(a, false, true), ExitCode::from(66));
        // With --continue-on-error and only unexpandable paths there is still
        // nothing to render (the "no readable Markdown inputs" message branch).
        let mut b = args(vec![dir.join("nope.md")]);
        b.continue_on_error = true;
        assert_eq!(run_batch(b, false, true), ExitCode::from(66));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn html_batch_renders_every_input_with_custom_css_and_font() {
        let dir = fresh_dir("html-ok");
        std::fs::write(dir.join("a.md"), "# Alpha\n\nBody.\n").unwrap();
        std::fs::write(dir.join("b.md"), "# Beta\n\nBody.\n").unwrap();
        let css = dir.join("custom.css");
        std::fs::write(&css, "body{background:#123456}").unwrap();
        let out_dir = dir.join("out");

        let mut a = args(vec![dir.join("a.md"), dir.join("b.md")]);
        a.out_dir = Some(out_dir.clone());
        a.workers = Some(2);
        a.batch_mode = BatchModeArg::Throughput;
        a.mem_budget = Some(1 << 30);
        a.timeout = Some(600);
        a.font = Some(FontArg::Serif);
        a.css = Some(css);

        assert_eq!(run_batch(a, false, true), ExitCode::SUCCESS);
        let a_html = std::fs::read_to_string(out_dir.join("a.html")).unwrap();
        assert!(a_html.contains("background:#123456"), "custom CSS applied");
        assert!(a_html.contains("Alpha"));
        assert!(out_dir.join("b.html").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pdf_batch_writes_outputs_alongside_inputs() {
        let dir = fresh_dir("pdf-ok");
        std::fs::write(dir.join("c.md"), "# C\n\nBody.\n").unwrap();
        let mut a = args(vec![dir.join("c.md")]);
        a.to = Target::Pdf;
        assert_eq!(run_batch(a, false, true), ExitCode::SUCCESS);
        let pdf = std::fs::read(dir.join("c.pdf")).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn both_batch_with_json_emits_the_receipt_and_succeeds() {
        let dir = fresh_dir("both-json");
        std::fs::write(dir.join("d.md"), "# D\n\nBody.\n").unwrap();
        let mut a = args(vec![dir.join("d.md")]);
        a.to = Target::Both;
        a.json = true; // receipt JSON goes to real stdout (data, not diagnostics)
        assert_eq!(run_batch(a, false, true), ExitCode::SUCCESS);
        assert!(dir.join("d.html").exists());
        let pdf = std::fs::read(dir.join("d.pdf")).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn continue_on_error_records_expansion_failures_and_still_succeeds() {
        let dir = fresh_dir("continue-expand");
        std::fs::write(dir.join("good.md"), "# Good\n\nBody.\n").unwrap();
        let mut a = args(vec![dir.join("good.md"), dir.join("nope.md")]);
        a.continue_on_error = true;
        assert_eq!(run_batch(a, false, true), ExitCode::SUCCESS);
        assert!(dir.join("good.html").exists(), "the valid input renders");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn strict_oversized_input_exits_with_the_input_error_code() {
        let dir = fresh_dir("oversized");
        std::fs::write(dir.join("a.md"), "# A body larger than the tiny cap\n").unwrap();
        let mut a = args(vec![dir.join("a.md")]);
        a.max_input_bytes = 8;
        assert_eq!(run_batch(a, false, true), ExitCode::from(66));
        assert!(!dir.join("a.html").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unwritable_out_dir_exits_with_the_output_error_code() {
        let dir = fresh_dir("unwritable-out");
        std::fs::write(dir.join("a.md"), "# A\n\nBody.\n").unwrap();
        // A regular file where a directory component is needed makes every
        // output write fail with an output-kind error.
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, "x").unwrap();
        let mut a = args(vec![dir.join("a.md")]);
        a.out_dir = Some(blocker.join("sub"));
        assert_eq!(run_batch(a, false, true), ExitCode::from(73));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
