//! Native-only batch renderer (bead `zmd.1.3`).
//!
//! Renders many Markdown inputs under a bounded worker budget using Asupersync
//! for structured concurrency, cancellation, and budgets, and emits a
//! deterministic receipt. This module is compiled ONLY with the `batch` cargo
//! feature; the render core, `--no-default-features`, and wasm32 builds never
//! see it, so the engine stays dependency-free. See
//! `docs/BATCH_ORCHESTRATION.md` and `docs/BATCH_WORKER_BUDGET.md`.
//!
//! Scheduling: inputs are split round-robin into exactly `workers` shards, each
//! rendered serially by one Asupersync task on a `workers`-thread runtime. This
//! bounds concurrent renders (and therefore peak memory) to the worker budget
//! without a shared queue, and a per-file `checkpoint` makes cancellation
//! cooperative at file granularity. CLI-authorized remote image preparation
//! additionally observes cancellation while downloading. Receipts are assembled
//! in deterministic input order regardless of completion order.
#![cfg(feature = "batch")]

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use asupersync::prelude::*;
use asupersync::runtime::RuntimeBuilder;

use crate::ast::{Block, Inline};
use crate::cli::protected_paths::{
    ProtectedInputs, normalize_lexical_path, output_keys_are_case_folded,
};
use crate::file_write::{OutputFile, write_outputs_staged};
#[cfg(test)]
use crate::parse_markdown;
use crate::{
    Document, HtmlOptions, PdfASettings, PdfImageAsset, PdfOptions, render_html_document,
    render_pdf_document, render_pdf_document_pdfa,
};

/// Conservative default per-job peak RSS estimate (bytes) for the memory
/// ceiling when the caller does not supply one.
const DEFAULT_PER_JOB_RSS: u64 = 64 * 1024 * 1024;
#[cfg(test)]
const DEFAULT_MAX_PDF_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_COLLECT_DIR_DEPTH: usize = 128;

// ---------------------------------------------------------------------------
// Worker-budget policy (bead zmd.1.1; docs/BATCH_WORKER_BUDGET.md)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchMode {
    Interactive,
    Throughput,
}

impl BatchMode {
    #[inline(always)]
    fn as_str(self) -> &'static str {
        match self {
            BatchMode::Interactive => "interactive",
            BatchMode::Throughput => "throughput",
        }
    }
}

/// Inputs to the deterministic worker-budget policy.
#[derive(Clone, Copy, Debug)]
pub struct BudgetInputs {
    /// Logical CPUs visible to the process.
    pub c_avail: usize,
    /// User worker cap (`0` = unset).
    pub c_cap: usize,
    pub mode: BatchMode,
    /// Soft memory ceiling in bytes (`0` = unbounded).
    pub mem_budget: u64,
    /// Per-job peak RSS estimate in bytes.
    pub per_job_rss: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerBudget {
    pub workers: usize,
    pub queue_depth: usize,
}

/// Deterministic, solver-free worker budget (the batch path of the policy).
pub fn worker_budget(input: &BudgetInputs) -> WorkerBudget {
    let c_avail = input.c_avail.max(1);

    // Desired concurrency from the user cap (clamped to CPUs) or all CPUs.
    let mut desired = if input.c_cap > 0 {
        input.c_cap.min(c_avail)
    } else {
        c_avail
    };
    // Interactive default reserves ~1/4 of cores so a blocking agent stays
    // responsive; an explicit cap opts out of the reservation.
    if input.mode == BatchMode::Interactive && input.c_cap == 0 {
        desired = (((c_avail as f64) * 0.75).floor() as usize).max(1);
    }

    // Memory ceiling: never run more concurrent jobs than the budget allows.
    let mem_workers = if input.mem_budget == 0 {
        usize::MAX
    } else {
        ((input.mem_budget / input.per_job_rss.max(1)).max(1)) as usize
    };

    let workers = desired.min(mem_workers).max(1);
    let queue_depth = queue_depth_for_workers(workers, c_avail);
    WorkerBudget {
        workers,
        queue_depth,
    }
}

fn queue_depth_for_workers(workers: usize, c_avail: usize) -> usize {
    // Saturating: `worker_budget` is public, so guard against overflow on
    // pathological (near-`usize::MAX`) inputs.
    workers
        .max(1)
        .saturating_mul(2)
        .clamp(2, c_avail.max(1).saturating_mul(4))
}

fn clamp_budget_to_input_count(
    mut budget: WorkerBudget,
    input_count: usize,
    c_avail: usize,
) -> WorkerBudget {
    budget.workers = budget.workers.min(input_count.max(1)).max(1);
    budget.queue_depth = queue_depth_for_workers(budget.workers, c_avail);
    budget
}

// ---------------------------------------------------------------------------
// Plan / options / receipt
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Html,
    Pdf,
    Both,
    /// One single-chapter EPUB per input (multi-file books are `fmd book`).
    Epub,
    /// One standalone vector-SVG poster per input.
    Svg,
}

impl OutputFormat {
    #[inline(always)]
    fn as_str(self) -> &'static str {
        match self {
            OutputFormat::Html => "html",
            OutputFormat::Pdf => "pdf",
            OutputFormat::Both => "both",
            OutputFormat::Epub => "epub",
            OutputFormat::Svg => "svg",
        }
    }
    #[inline(always)]
    fn wants_html(self) -> bool {
        matches!(self, OutputFormat::Html | OutputFormat::Both)
    }
    #[inline(always)]
    fn wants_pdf(self) -> bool {
        matches!(self, OutputFormat::Pdf | OutputFormat::Both)
    }
}

/// A fully-expanded, deterministically-ordered batch plan.
pub struct BatchPlan {
    pub inputs: Vec<PathBuf>,
    pub format: OutputFormat,
    /// Output directory; `None` writes alongside each input.
    pub out_dir: Option<PathBuf>,
}

/// Render + scheduling options for a batch run.
pub struct BatchOptions {
    /// HTML/EPUB authoring options. Combined HTML/PDF output requires the same
    /// effective dialect in both option sets; `None` and GFM-Plus are equivalent.
    pub html: HtmlOptions,
    pub pdf: PdfOptions,
    pub mode: BatchMode,
    /// User worker cap (`None` = derive from CPUs).
    pub workers: Option<usize>,
    /// Memory ceiling in bytes (`None` = unbounded). Enforced as a static
    /// concurrency cap (`mem_budget / 64 MiB-per-job`), not by measuring real
    /// resident memory.
    pub mem_budget: Option<u64>,
    /// When true, per-file failures do not fail the whole run.
    pub continue_on_error: bool,
    /// Wall-clock deadline in seconds (`None` = no deadline). Best-effort: it is
    /// checked at per-file `checkpoint`s, and the render core never checkpoints
    /// mid-file, so a single in-progress render runs to completion. CLI remote
    /// image preparation also observes cancellation while fetching. When it fires, the
    /// not-yet-started files are skipped and the receipt is marked `cancelled`.
    /// This is the CLI-reachable cancellation path (the crate forbids `unsafe`,
    /// so no POSIX signal handler is installed).
    pub timeout_secs: Option<u64>,
    /// Per-file input-size limit in bytes: a file larger than this is recorded as
    /// a failed entry rather than loaded whole, so a batch over a large tree
    /// cannot exhaust memory (mirrors the single-file `--max-input-bytes` guard).
    pub max_input_bytes: u64,
    /// Per auto-loaded local image asset limit in bytes. Applies to both HTML
    /// data-URI embedding and PDF image/SVG drawing, mirroring single-file
    /// `--max-pdf-image-bytes` behavior for file-input renders. The CLI also
    /// applies this cap to its authorized remote image downloads.
    pub max_pdf_image_bytes: u64,
}

/// CLI-owned network authority and diagnostic collection. Public library
/// entry points never construct this, so their existing offline behavior and
/// `BatchOptions` struct literals remain unchanged.
#[derive(Clone)]
pub(crate) struct BatchShell {
    remote_image_timeout_secs: Option<u64>,
    embed_remote_images: bool,
    svg_width_pt: Option<f32>,
    warnings: Arc<Mutex<Vec<BatchWarning>>>,
}

pub(crate) struct BatchWarning {
    pub input: PathBuf,
    pub code: &'static str,
    pub message: String,
}

impl BatchShell {
    pub(crate) fn new(
        remote_image_timeout_secs: Option<u64>,
        embed_remote_images: bool,
        svg_width_pt: Option<f32>,
    ) -> Self {
        Self {
            remote_image_timeout_secs,
            embed_remote_images,
            svg_width_pt,
            warnings: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub(crate) fn take_warnings(&self) -> Vec<BatchWarning> {
        let mut warnings = std::mem::take(
            &mut *self
                .warnings
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        );
        // Match the CLI's final receipt sort. Stable sorting retains each
        // document's source/render order independent of worker completion order.
        warnings.sort_by(|left, right| left.input.cmp(&right.input));
        warnings
    }
}

struct BatchHost<'a> {
    inputs: &'a [PathBuf],
    document_defaults: &'a crate::config::RenderDefaults,
    pdf_a: PdfASettings,
    shell: Option<&'a BatchShell>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Ok,
    Failed,
    Skipped,
}

/// The category of a per-file failure, so a strict-mode run can return the
/// documented exit code for the *first* failure rather than flattening every
/// failure to a generic render error. Mirrors the single-render exit codes:
/// input errors (66), output-write errors (73), render failures (70).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileErrorKind {
    /// Reading/expanding the input failed (missing, unreadable, oversized, or
    /// non-UTF-8) — maps to exit 66.
    Input,
    /// Writing an output (or creating the output directory) failed — exit 73.
    Output,
    /// The renderer itself failed on otherwise-valid input — exit 70.
    Render,
}

impl FileErrorKind {
    /// Stable machine selector for the receipt JSON.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Output => "output",
            Self::Render => "render",
        }
    }
}

#[derive(Clone, Debug)]
pub struct OutputEntry {
    pub path: PathBuf,
    pub bytes: usize,
    /// FNV-1a-64 content fingerprint (deterministic; not cryptographic).
    pub fnv1a64: u64,
}

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub input: PathBuf,
    pub status: FileStatus,
    pub outputs: Vec<OutputEntry>,
    pub error: Option<String>,
    /// The failure category (only set when `status == Failed`), used to pick the
    /// documented strict-mode exit code.
    pub error_kind: Option<FileErrorKind>,
}

impl FileEntry {
    fn skipped(input: &Path) -> Self {
        FileEntry {
            input: input.to_path_buf(),
            status: FileStatus::Skipped,
            outputs: Vec::new(),
            error: None,
            error_kind: None,
        }
    }

    /// A path that failed to expand into inputs (missing, or an unreadable
    /// directory), recorded as a per-file failure so a `--continue-on-error`
    /// receipt reports it without the run having aborted. An expansion failure
    /// is an input error.
    pub fn expansion_failure(input: &Path, message: String) -> Self {
        FileEntry {
            input: input.to_path_buf(),
            status: FileStatus::Failed,
            outputs: Vec::new(),
            error: Some(message),
            error_kind: Some(FileErrorKind::Input),
        }
    }
}

/// The deterministic outcome of a batch run. Golden fields are timing-free so
/// repeated runs over the same inputs produce byte-identical receipts.
pub struct BatchReceipt {
    pub format: OutputFormat,
    pub mode: BatchMode,
    pub workers: usize,
    pub queue_depth: usize,
    pub files: Vec<FileEntry>,
    pub cancelled: bool,
}

impl BatchReceipt {
    pub fn ok_count(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.status == FileStatus::Ok)
            .count()
    }

    /// The failure category of the first failed file in receipt order, so a
    /// strict-mode caller can return the documented exit code for that failure
    /// instead of flattening every failure to a generic render error.
    #[must_use]
    pub fn first_failure_kind(&self) -> Option<FileErrorKind> {
        self.files
            .iter()
            .find(|f| f.status == FileStatus::Failed)
            .and_then(|f| f.error_kind)
    }
    pub fn failed_count(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.status == FileStatus::Failed)
            .count()
    }
    pub fn skipped_count(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.status == FileStatus::Skipped)
            .count()
    }

    /// Deterministic, hand-rolled JSON (no third-party serializer). Stable key
    /// order; no timestamps.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(256 + self.files.len() * 96);
        out.push_str("{\"schema\":\"fmd-batch-receipt-v1\"");
        out.push_str(&format!(",\"format\":\"{}\"", self.format.as_str()));
        out.push_str(&format!(",\"batch_mode\":\"{}\"", self.mode.as_str()));
        out.push_str(&format!(",\"workers\":{}", self.workers));
        out.push_str(&format!(",\"queue_depth\":{}", self.queue_depth));
        out.push_str(&format!(",\"inputs\":{}", self.files.len()));
        out.push_str(&format!(",\"ok\":{}", self.ok_count()));
        out.push_str(&format!(",\"failed\":{}", self.failed_count()));
        out.push_str(&format!(",\"skipped\":{}", self.skipped_count()));
        out.push_str(&format!(",\"cancelled\":{}", self.cancelled));
        out.push_str(",\"files\":[");
        for (i, f) in self.files.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let status = match f.status {
                FileStatus::Ok => "ok",
                FileStatus::Failed => "failed",
                FileStatus::Skipped => "skipped",
            };
            out.push_str("{\"input\":\"");
            json_escape_into(&mut out, &f.input.to_string_lossy());
            out.push_str(&format!("\",\"status\":\"{status}\""));
            if let Some(err) = &f.error {
                out.push_str(",\"error\":\"");
                json_escape_into(&mut out, err);
                out.push('"');
            }
            if let Some(kind) = f.error_kind {
                out.push_str(&format!(",\"error_kind\":\"{}\"", kind.as_str()));
            }
            out.push_str(",\"outputs\":[");
            for (j, o) in f.outputs.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                out.push_str("{\"path\":\"");
                json_escape_into(&mut out, &o.path.to_string_lossy());
                out.push_str(&format!(
                    "\",\"bytes\":{},\"fnv1a64\":\"{:016x}\"}}",
                    o.bytes, o.fnv1a64
                ));
            }
            out.push_str("]}");
        }
        out.push_str("]}");
        out
    }
}

fn json_escape_into(out: &mut String, s: &str) {
    let bytes = s.as_bytes();
    let mut clean_start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0..=0x1f => {
                if clean_start < i {
                    out.push_str(&s[clean_start..i]);
                }
                use std::fmt::Write;
                let _ = write!(out, "\\u{b:04x}");
                clean_start = i + 1;
                continue;
            }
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
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

// ---------------------------------------------------------------------------
// Input expansion (native)
// ---------------------------------------------------------------------------

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

/// A CLI input path that could not be expanded (missing, or an unreadable
/// directory). Recorded rather than aborting the whole expansion so a batch can
/// honor `--continue-on-error` and still render the paths that are valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputError {
    pub path: PathBuf,
    pub message: String,
}

/// Outcome of expanding CLI input paths: the valid, sorted, de-duplicated
/// Markdown inputs plus any paths that failed to expand. Both lists are sorted so
/// the result is deterministic regardless of filesystem enumeration order.
#[derive(Clone, Debug, Default)]
pub struct ExpandedInputs {
    pub inputs: Vec<PathBuf>,
    pub errors: Vec<InputError>,
}

/// Expand files and directories (recursively collecting `*.md`/`*.markdown`) into
/// a deterministically-sorted, de-duplicated input list.
///
/// This is total: a missing top-level path or an unreadable subdirectory is
/// recorded in [`ExpandedInputs::errors`] instead of aborting, so one bad path
/// no longer discards every valid file in the run. The caller decides whether to
/// treat the errors as fatal (strict mode) or as per-file failures
/// (`--continue-on-error`).
pub fn expand_inputs(paths: &[PathBuf]) -> ExpandedInputs {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut errors: Vec<InputError> = Vec::new();
    for p in paths {
        match std::fs::metadata(p) {
            Ok(meta) if meta.is_dir() => collect_dir(p, &mut out, &mut errors),
            Ok(_) => out.push(p.clone()),
            Err(e) => errors.push(InputError {
                path: p.clone(),
                message: format!("cannot read input: {e}"),
            }),
        }
    }
    out.sort();
    out.dedup();
    errors.sort_by(|a, b| a.path.cmp(&b.path));
    errors.dedup();
    ExpandedInputs {
        inputs: out,
        errors,
    }
}

fn collect_dir(dir: &Path, out: &mut Vec<PathBuf>, errors: &mut Vec<InputError>) {
    collect_dir_with_depth(dir, out, errors, 0);
}

fn collect_dir_with_depth(
    dir: &Path,
    out: &mut Vec<PathBuf>,
    errors: &mut Vec<InputError>,
    depth: usize,
) {
    if depth >= MAX_COLLECT_DIR_DEPTH {
        errors.push(InputError {
            path: dir.to_path_buf(),
            message: format!(
                "directory nesting exceeds maximum depth {MAX_COLLECT_DIR_DEPTH}; skipped"
            ),
        });
        return;
    }

    // Read the directory into a sorted vector first so recursion order is
    // deterministic regardless of filesystem enumeration order. An unreadable
    // directory is recorded and skipped, not propagated as a whole-run failure.
    let read_dir = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            errors.push(InputError {
                path: dir.to_path_buf(),
                message: format!("cannot read directory: {e}"),
            });
            return;
        }
    };
    let mut entries: Vec<PathBuf> = read_dir.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for entry in entries {
        // Never follow symlinks during the recursive walk: a directory symlink
        // that forms a cycle would otherwise recurse without bound and overflow
        // the stack. (A symlink passed explicitly as a top-level input is still
        // honored by `expand_inputs`.)
        if entry.is_symlink() {
            continue;
        }
        if entry.is_dir() {
            collect_dir_with_depth(&entry, out, errors, depth + 1);
        } else if is_markdown(&entry) {
            out.push(entry);
        }
    }
}

// ---------------------------------------------------------------------------
// Per-file render (synchronous core)
// ---------------------------------------------------------------------------

fn output_path(input: &Path, out_dir: Option<&Path>, ext: &str) -> PathBuf {
    let stem = input.file_stem().unwrap_or_default();
    let mut name = stem.to_os_string();
    name.push(".");
    name.push(ext);
    match out_dir {
        Some(dir) => dir.join(name),
        None => match input.parent() {
            Some(parent) => parent.join(name),
            None => PathBuf::from(name),
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct OutputCollisionKey(String);

/// Extension-independent output identity. Two inputs collide when their
/// canonical parent/output-stem identity matches, since outputs differ only by
/// extension.
fn output_key(input: &Path, out_dir: Option<&Path>) -> OutputCollisionKey {
    let dir = out_dir
        .map(Path::to_path_buf)
        .or_else(|| input.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let dir = stable_dir_identity(&dir);
    let stem = input.file_stem().unwrap_or_default().to_string_lossy();
    let mut key = dir.to_string_lossy().replace('\\', "/");
    if !key.is_empty() && !key.ends_with('/') {
        key.push('/');
    }
    key.push_str(&stem);
    if output_keys_are_case_folded() {
        key = key.to_lowercase();
    }
    OutputCollisionKey(key)
}

fn stable_dir_identity(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| normalize_lexical_path(dir))
}

/// Map each input to `Some(first_index)` when an earlier input already claims its
/// output key (a flat-name collision under a shared `--out-dir`, e.g. `a/doc.md`
/// and `b/doc.md` both targeting `out/doc.*`). Deterministic in sorted input
/// order; the earliest input keeps the output and later ones are failed rather
/// than silently overwritten.
fn detect_output_collisions(inputs: &[PathBuf], out_dir: Option<&Path>) -> Vec<Option<usize>> {
    let mut seen: std::collections::HashMap<OutputCollisionKey, usize> =
        std::collections::HashMap::new();
    let mut collisions = vec![None; inputs.len()];
    for (i, input) in inputs.iter().enumerate() {
        let key = output_key(input, out_dir);
        match seen.get(&key) {
            Some(&first) => collisions[i] = Some(first),
            None => {
                seen.insert(key, i);
            }
        }
    }
    collisions
}

/// Read a Markdown input, refusing anything larger than `max_bytes` BEFORE
/// loading it whole (a `take`-bounded read, so an oversized file can't exhaust
/// memory). Mirrors the single-file `--max-input-bytes` guard. Returns a
/// human-readable error string on failure.
fn read_input_limited(input: &Path, max_bytes: u64) -> Result<String, String> {
    let file = std::fs::File::open(input).map_err(|e| format!("read failed: {e}"))?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read failed: {e}"))?;
    if bytes.len() as u64 > max_bytes {
        return Err(format!(
            "is larger than --max-input-bytes {max_bytes}; skipped"
        ));
    }
    String::from_utf8(bytes).map_err(|_| "read failed: input is not valid UTF-8".to_string())
}

/// Match ordinary native rendering: expand selected fragments recursively and
/// rebase their resource URLs to this input's directory. Keep consulted paths
/// even when a later include fails, so other jobs cannot overwrite them.
fn read_expanded_input(
    input: &Path,
    max_bytes: u64,
    input_paths: &mut Vec<PathBuf>,
    profile: Option<crate::Profile>,
) -> Result<String, String> {
    let source = read_input_limited(input, max_bytes)?;
    if !crate::transclude::has_includes(&source) {
        return Ok(source);
    }
    let expansion =
        crate::watch::expand_file_includes_with_profile(&source, input, max_bytes, profile);
    input_paths.extend(expansion.input_paths().map(Path::to_path_buf));
    expansion.result
}

/// Select local image source paths before resolving readable assets. Missing
/// paths and originals hidden by explicit overrides still belong to the source:
/// publishing there would make later renders depend on worker order.
fn auto_image_inputs(input: &Path, doc: &Document) -> Vec<(String, PathBuf)> {
    let base_dir = input
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut destinations = Vec::new();
    let lowered_doc = crate::safe_html::lower(doc);
    collect_image_destinations(&lowered_doc.blocks, &mut destinations);
    let mut seen = std::collections::BTreeSet::new();
    let mut inputs = Vec::new();
    for destination in destinations {
        let destination = destination.trim();
        if destination.is_empty() || !seen.insert(destination) {
            continue;
        }
        let Some(path) = auto_pdf_image_path(destination, base_dir) else {
            continue;
        };
        inputs.push((destination.to_string(), path));
    }
    inputs
}

fn append_auto_image_assets_for_input(
    input: &Path,
    doc: &Document,
    assets: &mut Vec<PdfImageAsset>,
    output_kind: &str,
    max_bytes: u64,
    input_paths: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let image_inputs = auto_image_inputs(input, doc);
    input_paths.extend(image_inputs.iter().map(|(_, path)| path.clone()));
    let base_dir = input
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let Ok(canonical_base_dir) = std::fs::canonicalize(base_dir) else {
        return Ok(());
    };
    for (destination, path) in image_inputs {
        if assets
            .iter()
            .any(|asset| asset.destination.trim() == destination)
        {
            continue;
        }
        let Ok(path) = std::fs::canonicalize(&path) else {
            continue;
        };
        if !path.starts_with(&canonical_base_dir) || !path.is_file() {
            continue;
        }
        let meta = std::fs::metadata(&path)
            .map_err(|e| format!("reading auto {output_kind} image {}: {e}", path.display()))?;
        let label = format!(
            "auto {output_kind} image asset {destination} from {}",
            path.display()
        );
        if meta.len() > max_bytes {
            return Err(format!(
                "{label} is {bytes} bytes; exceeds --max-pdf-image-bytes {limit}",
                bytes = meta.len(),
                limit = max_bytes
            ));
        }
        let file = std::fs::File::open(&path).map_err(|e| format!("reading {label}: {e}"))?;
        let mut bytes = Vec::new();
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|e| format!("reading {label}: {e}"))?;
        if bytes.len() as u64 > max_bytes {
            return Err(format!(
                "{label} is {} bytes; exceeds --max-pdf-image-bytes {max_bytes}",
                bytes.len()
            ));
        }
        assets.push(PdfImageAsset::new(destination, bytes));
        input_paths.push(path);
    }
    Ok(())
}

/// Native CLI preparation, before any output is published. A fetch failure
/// keeps the ordinary alt-text fallback; cancellation skips the whole job.
fn append_remote_image_assets_for_input(
    input: &Path,
    doc: &Document,
    assets: &mut Vec<PdfImageAsset>,
    max_bytes: u64,
    timeout_secs: u64,
    cancelled: &AtomicBool,
    warnings: &mut Vec<BatchWarning>,
) -> bool {
    use crate::cli::remote_images::{FetchError, fetch_remote_image_with_cancel, remote_image_url};

    let lowered = crate::safe_html::lower(doc);
    let mut destinations = Vec::new();
    collect_image_destinations(&lowered.blocks, &mut destinations);
    let mut attempted = std::collections::BTreeSet::new();
    let cancel_now = || {
        let stop = cancelled.load(Ordering::Relaxed)
            || Cx::current().is_some_and(|context| context.checkpoint().is_err());
        if stop {
            cancelled.store(true, Ordering::Relaxed);
        }
        stop
    };
    for destination in destinations {
        let Some(url) = remote_image_url(destination) else {
            continue;
        };
        if assets.iter().any(|asset| asset.destination.trim() == url) || !attempted.insert(url) {
            continue;
        }
        match fetch_remote_image_with_cancel(url, max_bytes, timeout_secs, &cancel_now) {
            Ok(bytes) => assets.push(PdfImageAsset::new(url, bytes)),
            Err(FetchError::Cancelled) => return false,
            Err(FetchError::Failed(reason)) => warnings.push(BatchWarning {
                input: input.to_path_buf(),
                code: "remote_image_fetch_failed",
                message: crate::cli::remote_images::warning_message(url, &reason),
            }),
        }
    }
    // Observe a deadline reached at the end of the final fetch before the
    // synchronous renderer starts. Non-network jobs retain file granularity.
    attempted.is_empty() || !cancel_now()
}

fn collect_image_destinations<'a>(blocks: &'a [Block], out: &mut Vec<&'a str>) {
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
            | Inline::SoftBreak
            | Inline::HardBreak
            | Inline::Html(_)
            | Inline::Math(_)
            | Inline::DisplayMath(_) => {}
        }
    }
}

fn auto_pdf_image_path(destination: &str, base_dir: &Path) -> Option<PathBuf> {
    let path_part = destination
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim();
    // Included destinations are rebased as URLs. Decode their path exactly
    // once after separating the suffix, just like single-document rendering;
    // encoded traversal and schemes remain subject to the same path checks.
    let decoded = crate::cli::source_origins::decode_path(path_part)?;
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

/// Discover dependencies for the entire plan before allowing any worker to
/// write. Keeping only paths bounds this pass to one parsed document at a time;
/// image bytes and rendered output remain subject to the normal worker budget.
fn source_overwrite_errors(
    plan: &BatchPlan,
    opts: &BatchOptions,
    host_inputs: &[PathBuf],
    cx: &Cx,
    cancelled: &AtomicBool,
    profile: Option<crate::Profile>,
) -> Vec<Option<String>> {
    let extensions: &[&str] = match plan.format {
        OutputFormat::Html => &["html"],
        OutputFormat::Pdf => &["pdf"],
        OutputFormat::Both => &["html", "pdf"],
        OutputFormat::Epub => &["epub"],
        OutputFormat::Svg => &["svg"],
    };
    let outputs: Vec<Vec<_>> = plan
        .inputs
        .iter()
        .map(|input| {
            extensions
                .iter()
                .map(|kind| (*kind, output_path(input, plan.out_dir.as_deref(), kind)))
                .collect()
        })
        .collect();
    // Inspect all source dependencies, including absent images and includes.
    // Creating a missing input would make another job depend on worker order
    // just as replacing an existing resource would.
    let mut readable = vec![false; plan.inputs.len()];
    let mut protected = ProtectedInputs::default();
    for path in plan.inputs.iter().chain(host_inputs) {
        protected.insert(path);
    }
    for (index, input) in plan.inputs.iter().enumerate() {
        if cancelled.load(Ordering::Relaxed) || cx.checkpoint().is_err() {
            cancelled.store(true, Ordering::Relaxed);
            break;
        }
        // Read/render failures still belong to the individual job's receipt.
        // Preserve its panic isolation while inspecting dependencies here.
        // The path collector survives an expansion error: an earlier fragment
        // remains an input even if a later include is missing or malformed.
        let mut include_paths = Vec::new();
        let resources = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let md = read_expanded_input(input, opts.max_input_bytes, &mut include_paths, profile)
                .ok()?;
            let doc = crate::parse_markdown_with_profile(&md, profile);
            Some(auto_image_inputs(input, &doc))
        }));
        for path in include_paths {
            protected.insert(&path);
        }
        if let Ok(Some(resources)) = resources {
            readable[index] = true;
            for (_, path) in resources {
                protected.insert(&path);
            }
        }
    }
    outputs
        .iter()
        .zip(readable)
        .map(|(outputs, readable)| {
            // Preserve input-error precedence for unreadable/oversized sources;
            // their primary paths still protect every other job's output.
            if !readable {
                return None;
            }
            outputs.iter().find_map(|(kind, output)| {
                protected.source_for(output).map(|source| {
                    format!(
                        "write {kind} failed: refusing to overwrite the input file {} with output {}; write to a distinct output directory",
                        source.display(),
                        output.display()
                    )
                })
            })
        })
        .collect()
}

/// Each worker keeps immutable shared options. Per-file metadata is merged
/// into fresh options, so one input cannot change the next input's defaults.
struct BatchRenderOptions {
    profile: Option<crate::Profile>,
    html: HtmlOptions,
    pdf: PdfOptions,
    pdf_a: PdfASettings,
    document_defaults: crate::config::RenderDefaults,
    max_input_bytes: u64,
    max_pdf_image_bytes: u64,
    shell: Option<BatchShell>,
}

impl BatchRenderOptions {
    fn html_for(&self, frontmatter: Option<&crate::parse::Frontmatter>) -> HtmlOptions {
        let mut options = self.html.clone();
        options.title = options
            .title
            .or_else(|| frontmatter.and_then(|fm| fm.title.clone()));
        options.author = options
            .author
            .or_else(|| frontmatter.and_then(|fm| fm.author.clone()));
        options.lang = options
            .lang
            .or_else(|| frontmatter.and_then(|fm| fm.lang.clone()))
            .or_else(|| self.document_defaults.lang.clone());
        options.toc |= frontmatter
            .and_then(|fm| fm.toc)
            .or(self.document_defaults.toc)
            .unwrap_or(false);
        options.toc_depth = options
            .toc_depth
            .or_else(|| frontmatter.and_then(|fm| fm.toc_depth))
            .or(self.document_defaults.toc_depth);
        options
    }

    fn pdf_for(&self, frontmatter: Option<&crate::parse::Frontmatter>) -> PdfOptions {
        let mut options = self.pdf.clone();
        options.title = options
            .title
            .or_else(|| frontmatter.and_then(|fm| fm.title.clone()));
        options.author = options
            .author
            .or_else(|| frontmatter.and_then(|fm| fm.author.clone()));
        options.lang = options
            .lang
            .or_else(|| frontmatter.and_then(|fm| fm.lang.clone()))
            .or_else(|| self.document_defaults.lang.clone());
        options.toc |= frontmatter
            .and_then(|fm| fm.toc)
            .or(self.document_defaults.toc)
            .unwrap_or(false);
        options.toc_depth = options
            .toc_depth
            .or_else(|| frontmatter.and_then(|fm| fm.toc_depth))
            .or(self.document_defaults.toc_depth);
        options
    }
}

fn render_one(
    input: &Path,
    format: OutputFormat,
    out_dir: Option<&Path>,
    options: &BatchRenderOptions,
    cancelled: &AtomicBool,
    warnings: &mut Vec<BatchWarning>,
) -> FileEntry {
    let mut input_paths = vec![input.to_path_buf()];
    let md = match read_expanded_input(
        input,
        options.max_input_bytes,
        &mut input_paths,
        options.profile,
    ) {
        Ok(text) => text,
        Err(e) => return failed(input, FileErrorKind::Input, e),
    };
    // Match native render: includes expand before the leading frontmatter is
    // interpreted. The AST parser skips that block; the render options must
    // separately receive its title, author, language and TOC settings.
    let frontmatter = crate::parse::split_frontmatter(&md).0;
    let doc = if options.document_defaults.smart_punctuation == Some(true) {
        crate::parse::parse_with_smart_punctuation(&md, options.profile)
    } else {
        crate::parse_markdown_with_profile(&md, options.profile)
    };
    if let Some(dir) = out_dir
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        return failed(
            input,
            FileErrorKind::Output,
            format!("create out-dir failed: {e}"),
        );
    }

    // Native HTML/EPUB embedding is explicit authority, never a consequence
    // of calling the public offline batch API. Resolve before rendering so
    // combined output shares one snapshot, including failed fetch attempts.
    let shared_images = if options
        .shell
        .as_ref()
        .is_some_and(|shell| shell.embed_remote_images)
        && (format.wants_html() || matches!(format, OutputFormat::Epub))
    {
        let mut images = options.html.image_assets.clone();
        if let Err(e) = append_auto_image_assets_for_input(
            input,
            &doc,
            &mut images,
            if matches!(format, OutputFormat::Epub) {
                "EPUB"
            } else {
                "HTML"
            },
            options.max_pdf_image_bytes,
            &mut input_paths,
        ) {
            return failed(input, FileErrorKind::Input, e);
        }
        if let Some(timeout_secs) = options
            .shell
            .as_ref()
            .and_then(|shell| shell.remote_image_timeout_secs)
            && !append_remote_image_assets_for_input(
                input,
                &doc,
                &mut images,
                options.max_pdf_image_bytes,
                timeout_secs,
                cancelled,
                warnings,
            )
        {
            return FileEntry::skipped(input);
        }
        Some(images)
    } else {
        None
    };

    let mut rendered = Vec::new();
    if format.wants_html() {
        let mut html_opts = options.html_for(frontmatter.as_ref());
        if let Some(images) = &shared_images {
            html_opts.image_assets.clone_from(images);
        } else if let Err(e) = append_auto_image_assets_for_input(
            input,
            &doc,
            &mut html_opts.image_assets,
            "HTML",
            options.max_pdf_image_bytes,
            &mut input_paths,
        ) {
            return failed(input, FileErrorKind::Input, e);
        }
        match render_html_document(&doc, &html_opts) {
            Ok(doc) => {
                let path = output_path(input, out_dir, "html");
                rendered.push(PendingOutput {
                    kind: "html",
                    path,
                    bytes: doc.into_bytes(),
                });
            }
            Err(e) => {
                return failed(
                    input,
                    FileErrorKind::Render,
                    format!("render html failed: {e}"),
                );
            }
        }
    }
    if format.wants_pdf() {
        let mut pdf_opts = options.pdf_for(frontmatter.as_ref());
        if let Some(images) = &shared_images {
            pdf_opts.image_assets.clone_from(images);
        } else if let Err(e) = append_auto_image_assets_for_input(
            input,
            &doc,
            &mut pdf_opts.image_assets,
            "PDF",
            options.max_pdf_image_bytes,
            &mut input_paths,
        ) {
            return failed(input, FileErrorKind::Input, e);
        }
        if let Some(shell) = &options.shell
            && shared_images.is_none()
            && let Some(timeout_secs) = shell.remote_image_timeout_secs
            && !append_remote_image_assets_for_input(
                input,
                &doc,
                &mut pdf_opts.image_assets,
                options.max_pdf_image_bytes,
                timeout_secs,
                cancelled,
                warnings,
            )
        {
            return FileEntry::skipped(input);
        }
        let pdf_result = if options.shell.is_some() {
            crate::render_pdf_document_with_diagnostics(
                &doc,
                &pdf_opts,
                options.pdf_a,
                crate::PdfEmitOptions::default(),
            )
            .map(|rendered| (rendered.bytes, rendered.warnings))
        } else {
            // Pure library batch calls have no warning recipient. Preserve
            // their bytes-only path and avoid collecting unused diagnostics.
            let bytes = if options.pdf_a.mode.is_a2b() {
                render_pdf_document_pdfa(&doc, &pdf_opts, options.pdf_a)
            } else {
                render_pdf_document(&doc, &pdf_opts)
            };
            bytes.map(|bytes| (bytes, Vec::new()))
        };
        match pdf_result {
            Ok((bytes, render_warnings)) => {
                warnings.extend(render_warnings.into_iter().map(|warning| BatchWarning {
                    input: input.to_path_buf(),
                    code: warning.code(),
                    message: warning.message(),
                }));
                // The native CLI promises a hard page budget. Library batch
                // calls keep the renderer's adaptive-target semantics. Check
                // before staging any output, including a combined HTML file.
                if options.shell.is_some()
                    && let Err(error) =
                        crate::cli::page_budget::check(&bytes, pdf_opts.fit_to_pages)
                {
                    return failed(
                        input,
                        FileErrorKind::Render,
                        format!("{}: {}", error.code, error.message),
                    );
                }
                let path = output_path(input, out_dir, "pdf");
                rendered.push(PendingOutput {
                    kind: "pdf",
                    path,
                    bytes,
                });
            }
            Err(e) => {
                return failed(
                    input,
                    FileErrorKind::Render,
                    format!("render pdf failed: {e}"),
                );
            }
        }
    }

    if matches!(format, OutputFormat::Epub) {
        let mut epub_opts = options.html_for(frontmatter.as_ref());
        if let Some(images) = &shared_images {
            epub_opts.image_assets.clone_from(images);
        } else if let Err(e) = append_auto_image_assets_for_input(
            input,
            &doc,
            &mut epub_opts.image_assets,
            "EPUB",
            options.max_pdf_image_bytes,
            &mut input_paths,
        ) {
            return failed(input, FileErrorKind::Input, e);
        }
        match crate::render_epub(&doc, &epub_opts) {
            Ok(bytes) => rendered.push(PendingOutput {
                kind: "epub",
                path: output_path(input, out_dir, "epub"),
                bytes,
            }),
            Err(e) => {
                return failed(
                    input,
                    FileErrorKind::Render,
                    format!("render epub failed: {e}"),
                );
            }
        }
    }
    if matches!(format, OutputFormat::Svg) {
        let mut images = options.pdf.image_assets.clone();
        if let Err(e) = append_auto_image_assets_for_input(
            input,
            &doc,
            &mut images,
            "SVG",
            options.max_pdf_image_bytes,
            &mut input_paths,
        ) {
            return failed(input, FileErrorKind::Input, e);
        }
        if let Some(timeout_secs) = options
            .shell
            .as_ref()
            .and_then(|shell| shell.remote_image_timeout_secs)
            && !append_remote_image_assets_for_input(
                input,
                &doc,
                &mut images,
                options.max_pdf_image_bytes,
                timeout_secs,
                cancelled,
                warnings,
            )
        {
            return FileEntry::skipped(input);
        }
        let mut svg_opts = crate::SvgOptions {
            theme: options.pdf.theme.clone(),
            toc: options.pdf.toc
                || frontmatter
                    .as_ref()
                    .and_then(|fm| fm.toc)
                    .or(options.document_defaults.toc)
                    .unwrap_or(false),
            toc_depth: options
                .pdf
                .toc_depth
                .or_else(|| frontmatter.as_ref().and_then(|fm| fm.toc_depth))
                .or(options.document_defaults.toc_depth),
            ..crate::SvgOptions::default()
        };
        if let Some(width) = options.shell.as_ref().and_then(|shell| shell.svg_width_pt) {
            svg_opts.max_width_pt = width;
        }
        let document = crate::apply_profile(&doc, options.profile);
        match crate::svg::render_svg_with_resources(
            &document,
            &svg_opts,
            &options.pdf.font_assets,
            &images,
        ) {
            Ok((bytes, _, svg_warnings)) => {
                if options.shell.is_some() {
                    warnings.extend(svg_warnings.into_iter().map(|warning| BatchWarning {
                        input: input.to_path_buf(),
                        code: warning.code,
                        message: warning.message,
                    }));
                }
                rendered.push(PendingOutput {
                    kind: "svg",
                    path: output_path(input, out_dir, "svg"),
                    bytes,
                });
            }
            Err(e) => {
                return failed(
                    input,
                    FileErrorKind::Render,
                    format!("render svg failed: {e}"),
                );
            }
        }
    }

    let mut protected = ProtectedInputs::default();
    for source in &input_paths {
        protected.insert(source);
    }
    for item in &rendered {
        if item.path.is_dir() {
            return failed(
                input,
                FileErrorKind::Output,
                format!("write {} failed: destination is a directory", item.kind),
            );
        }
        if let Some(source) = protected.source_for(&item.path) {
            return failed(
                input,
                FileErrorKind::Output,
                format!(
                    "write {} failed: refusing to overwrite the input file {} with output {}; write to a distinct output directory",
                    item.kind,
                    source.display(),
                    item.path.display()
                ),
            );
        }
    }

    let writes: Vec<OutputFile<'_>> = rendered
        .iter()
        .map(|item| OutputFile {
            path: &item.path,
            bytes: &item.bytes,
        })
        .collect();
    if let Err(err) = write_outputs_staged(&writes) {
        let kind = rendered
            .iter()
            .find(|item| item.path == err.path)
            .map(|item| item.kind)
            .unwrap_or("output");
        return failed(
            input,
            FileErrorKind::Output,
            format!("write {kind} failed: {}", err.source),
        );
    }

    let mut outputs = Vec::with_capacity(rendered.len());
    for item in rendered {
        let bytes_len = item.bytes.len();
        let fnv1a64 = fnv1a64(&item.bytes);
        outputs.push(OutputEntry {
            path: item.path,
            bytes: bytes_len,
            fnv1a64,
        });
    }

    FileEntry {
        input: input.to_path_buf(),
        status: FileStatus::Ok,
        outputs,
        error: None,
        error_kind: None,
    }
}

struct PendingOutput {
    kind: &'static str,
    path: PathBuf,
    bytes: Vec<u8>,
}

fn failed(input: &Path, kind: FileErrorKind, message: String) -> FileEntry {
    FileEntry {
        input: input.to_path_buf(),
        status: FileStatus::Failed,
        outputs: Vec::new(),
        error: Some(message),
        error_kind: Some(kind),
    }
}

// ---------------------------------------------------------------------------
// Async orchestration
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum BatchError {
    NoContext,
    /// The run was cancelled (the `--timeout` deadline fired, or the host
    /// cancelled the context) before it could complete normally.
    Cancelled,
    /// The top-level batch task panicked. Per-file renders are already isolated
    /// with `catch_unwind`, so this only fires for a panic outside that guard.
    Panicked,
}

impl std::fmt::Display for BatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BatchError::NoContext => write!(f, "runtime did not provide a root context"),
            BatchError::Cancelled => write!(f, "batch cancelled before completion (timeout)"),
            BatchError::Panicked => write!(f, "batch task panicked"),
        }
    }
}

/// Errors for the additive archival entry points. Keeping these separate from
/// [`BatchError`] preserves exhaustive matches used by existing batch hosts.
#[derive(Debug)]
pub enum BatchPdfAError {
    /// The publication policy does not apply to the requested output format.
    InvalidOptions(&'static str),
    /// Native orchestration failed before a receipt could be returned.
    Batch(BatchError),
}

impl std::fmt::Display for BatchPdfAError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidOptions(message) => write!(f, "{message}"),
            Self::Batch(error) => write!(f, "{error}"),
        }
    }
}

/// Render every input under the worker `budget`, returning a deterministic
/// receipt. `&Cx` first; the `Outcome` is preserved for the CLI boundary.
pub async fn render_batch(
    cx: &Cx,
    plan: BatchPlan,
    opts: &BatchOptions,
    budget: WorkerBudget,
) -> Outcome<BatchReceipt, BatchError> {
    render_batch_with_protected_inputs(
        cx,
        plan,
        opts,
        budget,
        BatchHost {
            inputs: &[],
            document_defaults: &crate::config::RenderDefaults::default(),
            pdf_a: PdfASettings::OFF,
            shell: None,
        },
    )
    .await
}

/// Render a batch with an explicit archival PDF policy. The existing
/// [`BatchOptions`] struct and [`render_batch`] entry point retain their defaults.
/// Strict failures are per-file render errors and never publish either sibling
/// of a combined HTML/PDF output. Non-default settings require PDF output.
pub async fn render_batch_pdfa(
    cx: &Cx,
    plan: BatchPlan,
    opts: &BatchOptions,
    budget: WorkerBudget,
    pdf_a: PdfASettings,
) -> Outcome<BatchReceipt, BatchPdfAError> {
    if let Err(error) = validate_pdf_a_output(plan.format, pdf_a) {
        return Outcome::Err(error);
    }
    match render_batch_with_protected_inputs(
        cx,
        plan,
        opts,
        budget,
        BatchHost {
            inputs: &[],
            document_defaults: &crate::config::RenderDefaults::default(),
            pdf_a,
            shell: None,
        },
    )
    .await
    {
        Outcome::Ok(receipt) => Outcome::Ok(receipt),
        Outcome::Err(error) => Outcome::Err(BatchPdfAError::Batch(error)),
        Outcome::Cancelled(cancelled) => Outcome::Cancelled(cancelled),
        Outcome::Panicked(panic) => Outcome::Panicked(panic),
    }
}

fn authoring_profile(
    format: OutputFormat,
    html: Option<crate::Profile>,
    pdf: Option<crate::Profile>,
) -> Result<Option<crate::Profile>, &'static str> {
    match format {
        OutputFormat::Both
            if (html == Some(crate::Profile::CommonMarkGfm))
                != (pdf == Some(crate::Profile::CommonMarkGfm)) =>
        {
            Err("HTML and PDF authoring profiles must select the same dialect for combined output")
        }
        OutputFormat::Html | OutputFormat::Epub | OutputFormat::Both => Ok(html),
        OutputFormat::Pdf | OutputFormat::Svg => Ok(pdf),
    }
}

async fn render_batch_with_protected_inputs(
    cx: &Cx,
    plan: BatchPlan,
    opts: &BatchOptions,
    budget: WorkerBudget,
    host: BatchHost<'_>,
) -> Outcome<BatchReceipt, BatchError> {
    // One expansion and AST supplies both outputs. Refuse conflicting source
    // grammars before discovery, resource reads or publication; keep the public
    // error enum and per-file receipt contract unchanged.
    let profile = match authoring_profile(plan.format, opts.html.profile, opts.pdf.profile) {
        Ok(profile) => profile,
        Err(message) => {
            return Outcome::Ok(BatchReceipt {
                format: plan.format,
                mode: opts.mode,
                workers: budget.workers.max(1),
                queue_depth: budget.queue_depth,
                files: plan
                    .inputs
                    .iter()
                    .map(|input| failed(input, FileErrorKind::Render, message.to_owned()))
                    .collect(),
                cancelled: false,
            });
        }
    };
    // Cooperative cancellation/budget observation at the batch boundary.
    if cx.checkpoint().is_err() {
        let files = plan
            .inputs
            .iter()
            .map(|input| FileEntry::skipped(input))
            .collect();
        return Outcome::Ok(BatchReceipt {
            format: plan.format,
            mode: opts.mode,
            workers: budget.workers.max(1),
            queue_depth: budget.queue_depth,
            files,
            cancelled: true,
        });
    }

    // Acquire the caller's ambient runtime handle BEFORE allocating preflight
    // state or spawning the timeout watchdog so off-runtime calls fail
    // immediately with `BatchError::NoContext` and leak no background threads.
    let handle = match Runtime::current_handle() {
        Some(h) => h,
        None => return Outcome::Err(BatchError::NoContext),
    };

    let workers = budget.workers.max(1);
    let collisions = Arc::new(detect_output_collisions(
        &plan.inputs,
        plan.out_dir.as_deref(),
    ));
    let cancelled = Arc::new(AtomicBool::new(false));

    // `--timeout` watchdog: a plain OS thread (no `unsafe`, no signal handler)
    // that flips `cancelled` once the deadline passes, so the cooperative
    // per-file checkpoint observes it and the run stops cleanly. `watchdog_done`
    // lets us wake it the instant the batch finishes so it never lingers.
    let watchdog_done = Arc::new(AtomicBool::new(false));
    let watchdog = opts.timeout_secs.filter(|&s| s > 0).map(|secs| {
        let cancelled = Arc::clone(&cancelled);
        let done = Arc::clone(&watchdog_done);
        std::thread::spawn(move || {
            // Measure the deadline against a monotonic clock, not a sum of
            // nominal sleeps (which drift long under CPU pressure).
            let start = std::time::Instant::now();
            let deadline = std::time::Duration::from_secs(secs);
            while start.elapsed() < deadline {
                if done.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            // Only signal cancellation if the batch has NOT already finished:
            // a run that completes during the final sleep must not be reported
            // as cancelled (a cancelled receipt must imply skipped work).
            if !done.load(Ordering::Relaxed) {
                cancelled.store(true, Ordering::Relaxed);
            }
        })
    });

    let overwrite_errors = Arc::new(source_overwrite_errors(
        &plan,
        opts,
        host.inputs,
        cx,
        &cancelled,
        profile,
    ));
    let inputs = Arc::new(plan.inputs);

    // Spawn onto the caller's runtime handle (never constructing a parallel
    // executor). Clone the caller-owned `Cx` into every worker shard so
    // mid-batch cancellation on the caller's `Cx` propagates immediately to
    // per-file checkpoints even though `handle.spawn` assigns each shard its
    // own task-local `Cx`.
    let mut tasks = Vec::with_capacity(workers);
    for w in 0..workers {
        let inputs = Arc::clone(&inputs);
        let cancelled = Arc::clone(&cancelled);
        let caller_cx = cx.clone();
        let collisions = Arc::clone(&collisions);
        let overwrite_errors = Arc::clone(&overwrite_errors);
        let options = BatchRenderOptions {
            profile,
            html: opts.html.clone(),
            pdf: opts.pdf.clone(),
            pdf_a: host.pdf_a,
            document_defaults: host.document_defaults.clone(),
            max_input_bytes: opts.max_input_bytes,
            max_pdf_image_bytes: opts.max_pdf_image_bytes,
            shell: host.shell.cloned(),
        };
        let out_dir = plan.out_dir.clone();
        let format = plan.format;
        tasks.push(handle.spawn(async move {
            let mut entries: Vec<(usize, FileEntry)> = Vec::new();
            let mut stop = false;
            let mut i = w;
            while i < inputs.len() {
                let mut warnings = Vec::new();
                let cancel_now = stop
                    || cancelled.load(Ordering::Relaxed)
                    || caller_cx.checkpoint().is_err()
                    || Cx::current().is_some_and(|tcx| tcx.checkpoint().is_err());
                let entry = if cancel_now {
                    stop = true;
                    cancelled.store(true, Ordering::Relaxed);
                    FileEntry::skipped(&inputs[i])
                } else if let Some(first) = collisions[i] {
                    // Refuse to silently overwrite an earlier input's output.
                    failed(
                        &inputs[i],
                        FileErrorKind::Output,
                        format!(
                            "output path collides with earlier input {} (same name under --out-dir); rename or use distinct output directories",
                            inputs[first].display()
                        ),
                    )
                } else if let Some(message) = &overwrite_errors[i] {
                    failed(&inputs[i], FileErrorKind::Output, message.clone())
                } else {
                    // Isolate a renderer panic to this one file (in unwind builds;
                    // release uses panic=abort, where a panic ends the process the
                    // same as the single-file render path). The engine is designed
                    // panic-free, so this is defense-in-depth.
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        render_one(
                            &inputs[i],
                            format,
                            out_dir.as_deref(),
                            &options,
                            &cancelled,
                            &mut warnings,
                        )
                    }))
                    .unwrap_or_else(|_| {
                        failed(
                            &inputs[i],
                            FileErrorKind::Render,
                            "render panicked".to_string(),
                        )
                    })
                };
                if entry.status != FileStatus::Skipped
                    && let Some(shell) = &options.shell
                {
                    shell.warnings.lock().unwrap_or_else(|error| error.into_inner()).extend(warnings);
                }
                entries.push((i, entry));
                i += workers;
            }
            entries
        }));
    }

    // Reassemble in deterministic input order. Workers always push an entry for
    // every index they own, so the `None` fallback below is only a defensive
    // guard (e.g. against a force-cancelled shard at runtime shutdown).
    let mut slots: Vec<Option<FileEntry>> = (0..inputs.len()).map(|_| None).collect();
    for task in tasks {
        for (idx, entry) in task.await {
            if let Some(slot) = slots.get_mut(idx) {
                *slot = Some(entry);
            }
        }
    }
    let files: Vec<FileEntry> = slots
        .into_iter()
        .enumerate()
        .map(|(idx, slot)| slot.unwrap_or_else(|| FileEntry::skipped(&inputs[idx])))
        .collect();

    // Wake and reap the watchdog (it exits within one 50 ms poll).
    watchdog_done.store(true, Ordering::Relaxed);
    if let Some(handle) = watchdog {
        let _ = handle.join();
    }

    // Derive `cancelled` from whether any file was actually skipped, not from the
    // raw cancel flag: a run that completes cleanly (e.g. right as the --timeout
    // watchdog's deadline passes) must never be reported cancelled. A cancelled
    // receipt therefore always implies skipped work.
    let cancelled_run = files.iter().any(|f| f.status == FileStatus::Skipped);

    Outcome::Ok(BatchReceipt {
        format: plan.format,
        mode: opts.mode,
        workers,
        queue_depth: budget.queue_depth,
        files,
        cancelled: cancelled_run,
    })
}

/// Native entry point: size a multi-thread runtime to the worker budget, drive
/// the batch, and return the receipt. Used by the `fmd batch` CLI command.
pub fn run_batch_blocking(
    plan: BatchPlan,
    opts: &BatchOptions,
) -> Result<BatchReceipt, BatchError> {
    run_batch_blocking_with_protected_inputs(
        plan,
        opts,
        &[],
        &crate::config::RenderDefaults::default(),
        PdfASettings::OFF,
        None,
    )
}

/// Native blocking entry point with the same archival policy as
/// [`render_batch_pdfa`]. Existing callers can continue using
/// [`run_batch_blocking`] without changing their options or output bytes.
pub fn run_batch_blocking_pdfa(
    plan: BatchPlan,
    opts: &BatchOptions,
    pdf_a: PdfASettings,
) -> Result<BatchReceipt, BatchPdfAError> {
    validate_pdf_a_output(plan.format, pdf_a)?;
    run_batch_blocking_with_protected_inputs(
        plan,
        opts,
        &[],
        &crate::config::RenderDefaults::default(),
        pdf_a,
        None,
    )
    .map_err(BatchPdfAError::Batch)
}

fn validate_pdf_a_output(format: OutputFormat, pdf_a: PdfASettings) -> Result<(), BatchPdfAError> {
    if pdf_a.strict && !pdf_a.mode.is_a2b() {
        return Err(BatchPdfAError::InvalidOptions(
            "strict archival PDF requires the PDF/A-2b profile",
        ));
    }
    if pdf_a.mode.is_a2b() && !format.wants_pdf() {
        return Err(BatchPdfAError::InvalidOptions(
            "archival PDF settings require PDF or combined HTML/PDF output",
        ));
    }
    Ok(())
}

/// Host-only resources (CSS, fonts, explicit images and configuration) arrive
/// as bytes in render options, so the CLI supplies their source paths here.
/// Document defaults stay separate from explicit options until each input's
/// frontmatter has been read, preserving flag > frontmatter > config precedence.
pub(crate) fn run_batch_blocking_with_protected_inputs(
    plan: BatchPlan,
    opts: &BatchOptions,
    host_inputs: &[PathBuf],
    document_defaults: &crate::config::RenderDefaults,
    pdf_a: PdfASettings,
    shell: Option<&BatchShell>,
) -> Result<BatchReceipt, BatchError> {
    let c_avail = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let mut budget = worker_budget(&BudgetInputs {
        c_avail,
        c_cap: opts.workers.unwrap_or(0),
        mode: opts.mode,
        mem_budget: opts.mem_budget.unwrap_or(0),
        per_job_rss: DEFAULT_PER_JOB_RSS,
    });
    // Never spawn more workers (or runtime threads) than there are inputs, and
    // keep the public receipt's queue depth aligned with the clamped worker
    // count.
    budget = clamp_budget_to_input_count(budget, plan.inputs.len(), c_avail);

    let runtime = RuntimeBuilder::multi_thread()
        .worker_threads(budget.workers)
        .build()
        .map_err(|_| BatchError::NoContext)?;

    let outcome = runtime.block_on(async move {
        match Cx::current() {
            Some(cx) => {
                render_batch_with_protected_inputs(
                    &cx,
                    plan,
                    opts,
                    budget,
                    BatchHost {
                        inputs: host_inputs,
                        document_defaults,
                        pdf_a,
                        shell,
                    },
                )
                .await
            }
            None => Outcome::Err(BatchError::NoContext),
        }
    });

    // `render_batch` folds its own per-file cancellation into `Ok(receipt)`, so in
    // normal operation only `Ok`/`Err` occur here. The remaining arms fire only if
    // the top-level `block_on` task itself is cancelled or panics; handle each
    // explicitly rather than mislabeling a panic as a timeout.
    match outcome {
        Outcome::Ok(receipt) => Ok(receipt),
        Outcome::Err(e) => Err(e),
        Outcome::Cancelled(_) => Err(BatchError::Cancelled),
        Outcome::Panicked(_) => Err(BatchError::Panicked),
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn inputs(c_avail: usize, c_cap: usize, mode: BatchMode, mem: u64, rss: u64) -> BudgetInputs {
        BudgetInputs {
            c_avail,
            c_cap,
            mode,
            mem_budget: mem,
            per_job_rss: rss,
        }
    }

    /// Create a fresh, unique temp directory for a test. The per-test `tag` plus
    /// the process id plus a monotonic counter keep concurrently-running tests
    /// from sharing a directory.
    fn fresh_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::AtomicU64;
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fmd-batch-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Default single-worker throughput options with the bundled fonts (valid).
    fn throughput_opts() -> BatchOptions {
        BatchOptions {
            html: HtmlOptions::default(),
            pdf: PdfOptions::default(),
            mode: BatchMode::Throughput,
            workers: Some(1),
            mem_budget: None,
            continue_on_error: true,
            timeout_secs: None,
            max_input_bytes: 64 * 1024 * 1024,
            max_pdf_image_bytes: DEFAULT_MAX_PDF_IMAGE_BYTES,
        }
    }

    /// Markdown bytes that are not a valid TrueType font; supplying them in a
    /// font slot makes `render_html`/`render_pdf` fail during font validation.
    fn bad_font() -> crate::FontAssets {
        crate::FontAssets {
            body_regular: Some(vec![0u8, 1, 2, 3]),
            ..crate::FontAssets::default()
        }
    }

    #[test]
    fn worker_budget_matches_documented_examples() {
        // c=1 → single worker, queue floor 2.
        let b = worker_budget(&inputs(1, 0, BatchMode::Throughput, 0, DEFAULT_PER_JOB_RSS));
        assert_eq!(
            b,
            WorkerBudget {
                workers: 1,
                queue_depth: 2
            }
        );
        // throughput uses all cores.
        assert_eq!(
            worker_budget(&inputs(8, 0, BatchMode::Throughput, 0, DEFAULT_PER_JOB_RSS)).workers,
            8
        );
        // interactive default reserves ~1/4.
        assert_eq!(
            worker_budget(&inputs(
                8,
                0,
                BatchMode::Interactive,
                0,
                DEFAULT_PER_JOB_RSS
            ))
            .workers,
            6
        );
        // cap below cores respected.
        assert_eq!(
            worker_budget(&inputs(
                8,
                3,
                BatchMode::Interactive,
                0,
                DEFAULT_PER_JOB_RSS
            ))
            .workers,
            3
        );
        // cap above cores clamps to cores.
        assert_eq!(
            worker_budget(&inputs(
                4,
                16,
                BatchMode::Throughput,
                0,
                DEFAULT_PER_JOB_RSS
            ))
            .workers,
            4
        );
        // memory ceiling dominates.
        assert_eq!(
            worker_budget(&inputs(
                8,
                0,
                BatchMode::Throughput,
                2 * 1024 * 1024 * 1024,
                512 * 1024 * 1024
            ))
            .workers,
            4
        );
        // tight memory still yields at least one worker.
        assert_eq!(
            worker_budget(&inputs(
                8,
                0,
                BatchMode::Throughput,
                100 * 1024 * 1024,
                64 * 1024 * 1024
            ))
            .workers,
            1
        );
    }

    #[test]
    fn output_path_derivation() {
        assert_eq!(
            output_path(Path::new("/a/b/doc.md"), None, "html"),
            PathBuf::from("/a/b/doc.html")
        );
        assert_eq!(
            output_path(Path::new("/a/b/doc.md"), Some(Path::new("/out")), "pdf"),
            PathBuf::from("/out/doc.pdf")
        );
    }

    #[test]
    fn fnv1a64_is_deterministic_and_sensitive() {
        assert_eq!(fnv1a64(b"hello"), fnv1a64(b"hello"));
        assert_ne!(fnv1a64(b"hello"), fnv1a64(b"hellp"));
    }

    #[test]
    fn receipt_json_is_deterministic_and_well_formed() {
        let receipt = BatchReceipt {
            format: OutputFormat::Both,
            mode: BatchMode::Interactive,
            workers: 2,
            queue_depth: 4,
            files: vec![
                FileEntry {
                    input: PathBuf::from("a.md"),
                    status: FileStatus::Ok,
                    outputs: vec![OutputEntry {
                        path: PathBuf::from("a.html"),
                        bytes: 10,
                        fnv1a64: 0x1234,
                    }],
                    error: None,
                    error_kind: None,
                },
                FileEntry {
                    input: PathBuf::from("bad.md"),
                    status: FileStatus::Failed,
                    outputs: vec![],
                    error: Some("render html failed: x".to_string()),
                    error_kind: Some(FileErrorKind::Render),
                },
            ],
            cancelled: false,
        };
        let a = receipt.to_json();
        let b = receipt.to_json();
        assert_eq!(a, b);
        assert!(a.contains("\"schema\":\"fmd-batch-receipt-v1\""));
        assert!(a.contains("\"ok\":1"));
        assert!(a.contains("\"failed\":1"));
        assert!(a.contains("\"fnv1a64\":\"0000000000001234\""));
        assert_eq!(receipt.ok_count(), 1);
        assert_eq!(receipt.failed_count(), 1);
    }

    #[test]
    fn render_batch_e2e_is_parallel_and_deterministic() {
        // Unique temp dir with a handful of Markdown inputs.
        let dir = std::env::temp_dir().join(format!("fmd-batch-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fixtures = [
            ("a.md", "# Alpha\n\nA short paragraph."),
            ("b.md", "- one\n- two\n  - nested"),
            ("c.md", "| H |\n|---|\n| 1 |"),
            ("d.md", "> quoted\n\n```rust\nfn main() {}\n```"),
            ("e.md", "Plain text with a [link](https://example.com)."),
        ];
        for (name, body) in fixtures {
            std::fs::write(dir.join(name), body).unwrap();
        }

        let inputs = expand_inputs(std::slice::from_ref(&dir)).inputs;
        assert_eq!(inputs.len(), 5, "directory expansion collected every .md");

        let out_dir = dir.join("out");
        let make_plan = || BatchPlan {
            inputs: inputs.clone(),
            format: OutputFormat::Both,
            out_dir: Some(out_dir.clone()),
        };
        let opts = BatchOptions {
            html: HtmlOptions::default(),
            pdf: PdfOptions::default(),
            mode: BatchMode::Throughput,
            workers: Some(3), // exercise the multi-thread scheduler
            mem_budget: None,
            continue_on_error: true,
            timeout_secs: None,
            max_input_bytes: 64 * 1024 * 1024,
            max_pdf_image_bytes: DEFAULT_MAX_PDF_IMAGE_BYTES,
        };

        let r1 = run_batch_blocking(make_plan(), &opts).unwrap();
        let r2 = run_batch_blocking(make_plan(), &opts).unwrap();

        assert_eq!(r1.ok_count(), 5);
        assert_eq!(r1.failed_count(), 0);
        assert_eq!(r1.skipped_count(), 0);
        assert!(!r1.cancelled);
        assert_eq!(r1.workers, 3, "bounded to the worker budget");

        // The receipt is timing-free, so two runs over the same inputs are
        // byte-identical regardless of worker scheduling order.
        assert_eq!(r1.to_json(), r2.to_json());

        // Files are reported in deterministic (sorted) input order.
        let order: Vec<String> = r1
            .files
            .iter()
            .filter_map(|f| {
                f.input
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .collect();
        assert_eq!(order, ["a.md", "b.md", "c.md", "d.md", "e.md"]);

        // Both outputs were actually written for each input.
        for (name, _) in fixtures {
            let stem = name.trim_end_matches(".md");
            assert!(out_dir.join(format!("{stem}.html")).exists());
            assert!(out_dir.join(format!("{stem}.pdf")).exists());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn output_collisions_are_detected_not_silently_overwritten() {
        // Pure detection: two distinct inputs whose flat output names collide
        // under one --out-dir. The earliest (sorted) keeps the output; the later
        // is flagged, never silently overwritten.
        let out = Some(Path::new("/out"));
        let inputs = vec![
            PathBuf::from("/a/doc.md"),
            PathBuf::from("/b/doc.md"),
            PathBuf::from("/a/other.md"),
        ];
        let collisions = detect_output_collisions(&inputs, out);
        assert_eq!(collisions[0], None, "first claimant keeps the output");
        assert_eq!(collisions[1], Some(0), "second collides with input 0");
        assert_eq!(collisions[2], None, "distinct stem does not collide");

        let case_inputs = vec![PathBuf::from("/a/Doc.md"), PathBuf::from("/b/doc.md")];
        let case_collisions = detect_output_collisions(&case_inputs, out);
        if output_keys_are_case_folded() {
            assert_eq!(
                case_collisions[1],
                Some(0),
                "case variants target the same file on case-insensitive filesystems"
            );
        } else {
            assert!(
                case_collisions.iter().all(Option::is_none),
                "case variants should stay distinct on case-sensitive filesystems"
            );
        }

        // No collisions when writing alongside each input (distinct parents).
        let alongside = detect_output_collisions(&inputs, None);
        assert!(alongside.iter().all(Option::is_none));
    }

    #[test]
    fn lexical_normalization_preserves_leading_parent_components() {
        assert_eq!(
            normalize_lexical_path(Path::new("../../out")),
            PathBuf::from("../../out")
        );
        assert_eq!(
            normalize_lexical_path(Path::new("a/../../out")),
            PathBuf::from("../out")
        );
        assert_eq!(
            normalize_lexical_path(Path::new("./a/../out")),
            PathBuf::from("out")
        );
    }

    #[cfg(unix)]
    #[test]
    fn output_collisions_canonicalize_alongside_parent_aliases() {
        let dir = fresh_dir("collision-alias");
        let real = dir.join("real");
        let alias = dir.join("alias");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("doc.md"), "# real").unwrap();
        std::os::unix::fs::symlink(&real, &alias).unwrap();

        let inputs = vec![real.join("doc.md"), alias.join("doc.md")];
        let collisions = detect_output_collisions(&inputs, None);
        assert_eq!(collisions[0], None);
        assert_eq!(
            collisions[1],
            Some(0),
            "symlinked parent aliases must not race the same alongside output"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_batch_cancelled_at_boundary_skips_all_and_leaks_no_output() {
        // Deterministic cancellation injection (zmd.1.4): cancelling the context
        // before `render_batch` observes its boundary checkpoint makes the
        // outcome deterministic (unlike a mid-run cancel, whose skipped set would
        // depend on scheduling). The same `checkpoint()` path also surfaces
        // runtime budget exhaustion (CancelKind::PollQuota / CostBudget), so this
        // covers the budget-refusal accounting too. We assert that every input is
        // accounted as Skipped, the receipt is marked cancelled, and — crucially
        // for "no leaks" — nothing was rendered, so no output file was written and
        // no worker region was left running (render_batch returns before spawning).
        use asupersync::prelude::{CancelKind, Cx, Outcome, RuntimeBuilder};

        let dir = std::env::temp_dir().join(format!("fmd-batch-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.md", "b.md", "c.md"] {
            std::fs::write(dir.join(name), "# Title\n\nbody").unwrap();
        }
        let inputs = expand_inputs(std::slice::from_ref(&dir)).inputs;
        assert_eq!(inputs.len(), 3);
        let out_dir = dir.join("out");
        let plan = BatchPlan {
            inputs,
            format: OutputFormat::Both,
            out_dir: Some(out_dir.clone()),
        };
        let opts = BatchOptions {
            html: HtmlOptions::default(),
            pdf: PdfOptions::default(),
            mode: BatchMode::Throughput,
            workers: Some(2),
            mem_budget: None,
            continue_on_error: true,
            timeout_secs: None,
            max_input_bytes: 64 * 1024 * 1024,
            max_pdf_image_bytes: DEFAULT_MAX_PDF_IMAGE_BYTES,
        };
        let budget = WorkerBudget {
            workers: 2,
            queue_depth: 4,
        };

        let runtime = RuntimeBuilder::current_thread().build().unwrap();
        let receipt = runtime.block_on(async move {
            let cx = Cx::current().expect("block_on installs a root Cx");
            cx.cancel_with(CancelKind::User, Some("zmd.1.4 cancel test"));
            match render_batch(&cx, plan, &opts, budget).await {
                Outcome::Ok(r) => r,
                _ => panic!("render_batch should return Ok(receipt) even when cancelled"),
            }
        });

        assert!(
            receipt.cancelled,
            "a cancelled context must mark the receipt cancelled"
        );
        assert_eq!(
            receipt.skipped_count(),
            3,
            "every input is accounted as skipped"
        );
        assert_eq!(receipt.ok_count(), 0);
        assert_eq!(receipt.failed_count(), 0);

        // No leaks: nothing was rendered, so the output directory was never
        // created (or is empty if it pre-existed).
        let leaked = out_dir.exists()
            && std::fs::read_dir(&out_dir)
                .map(|mut entries| entries.next().is_some())
                .unwrap_or(false);
        assert!(
            !leaked,
            "a cancelled-before-start batch must not write any output"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_budget_memory_and_zero_cpu_edges() {
        // Memory-constrained: floor(256 MiB / 64 MiB) = 4 dominates 8 desired.
        assert_eq!(
            worker_budget(&inputs(
                8,
                0,
                BatchMode::Throughput,
                256 * 1024 * 1024,
                64 * 1024 * 1024
            ))
            .workers,
            4
        );
        // c_avail = 0 is clamped up to one core (never zero workers).
        let z = worker_budget(&inputs(
            0,
            0,
            BatchMode::Interactive,
            0,
            DEFAULT_PER_JOB_RSS,
        ));
        assert_eq!(
            z,
            WorkerBudget {
                workers: 1,
                queue_depth: 2
            }
        );
        // An explicit cap opts out of the interactive reservation: cap below
        // cores is honored exactly even in interactive mode.
        assert_eq!(
            worker_budget(&inputs(
                16,
                5,
                BatchMode::Interactive,
                0,
                DEFAULT_PER_JOB_RSS
            ))
            .workers,
            5
        );
        // queue_depth tracks 2x workers (one in-flight + one queued per worker).
        assert_eq!(
            worker_budget(&inputs(8, 0, BatchMode::Throughput, 0, DEFAULT_PER_JOB_RSS)).queue_depth,
            16
        );
    }

    #[test]
    fn worker_clamp_recomputes_queue_depth_for_receipts() {
        let budget = WorkerBudget {
            workers: 8,
            queue_depth: 16,
        };
        assert_eq!(
            clamp_budget_to_input_count(budget, 2, 8),
            WorkerBudget {
                workers: 2,
                queue_depth: 4
            }
        );
    }

    #[test]
    fn json_escape_into_covers_every_escape_path() {
        // Exercises each arm of `json_escape_into`: quote, backslash, the three
        // named whitespace escapes, a sub-0x20 control char (\uXXXX), and a
        // passthrough character.
        let mut out = String::new();
        json_escape_into(&mut out, "\"\\\n\r\t\u{0001}z");
        assert_eq!(out, "\\\"\\\\\\n\\r\\t\\u0001z");
    }

    #[test]
    fn batch_error_display_names_the_failure() {
        assert_eq!(
            format!("{}", BatchError::NoContext),
            "runtime did not provide a root context"
        );
    }

    #[test]
    fn receipt_json_covers_html_pdf_formats_and_skipped_status() {
        // Html-format receipt carrying a Skipped file: covers the "html" format
        // string and the "skipped" file-status string in `to_json`.
        let html = BatchReceipt {
            format: OutputFormat::Html,
            mode: BatchMode::Throughput,
            workers: 1,
            queue_depth: 2,
            files: vec![FileEntry::skipped(Path::new("x.md"))],
            cancelled: true,
        };
        let j = html.to_json();
        assert!(j.contains("\"format\":\"html\""));
        assert!(j.contains("\"status\":\"skipped\""));
        assert!(j.contains("\"skipped\":1"));
        assert_eq!(html.skipped_count(), 1);

        // Pdf-format receipt: covers the "pdf" format string.
        let pdf = BatchReceipt {
            format: OutputFormat::Pdf,
            mode: BatchMode::Throughput,
            workers: 1,
            queue_depth: 2,
            files: Vec::new(),
            cancelled: false,
        };
        assert!(pdf.to_json().contains("\"format\":\"pdf\""));
    }

    #[test]
    fn output_path_without_parent_yields_bare_name() {
        // The filesystem root has no parent and no file stem, so the `None`
        // parent arm builds a bare `.<ext>` name rather than panicking.
        assert_eq!(
            output_path(Path::new("/"), None, "html"),
            PathBuf::from(".html")
        );
    }

    #[test]
    fn expand_inputs_accepts_files_and_records_missing_paths() {
        let dir = fresh_dir("file-direct");
        let f = dir.join("solo.md");
        std::fs::write(&f, "# solo").unwrap();

        // A plain file path is accepted directly (the non-directory branch of
        // `expand_inputs`) and the same file given twice is de-duplicated.
        let got = expand_inputs(&[f.clone(), f.clone()]);
        assert_eq!(got.inputs, vec![f.clone()]);
        assert!(got.errors.is_empty());

        // A path that does not exist is RECORDED as an expansion error rather than
        // aborting the whole run, and the valid file alongside it still expands —
        // so --continue-on-error can render the good inputs.
        let missing = dir.join("nope.md");
        let got = expand_inputs(&[f.clone(), missing.clone()]);
        assert_eq!(got.inputs, vec![f.clone()], "valid file still expanded");
        assert_eq!(got.errors.len(), 1, "missing path recorded as one error");
        assert_eq!(got.errors[0].path, missing);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn continue_on_error_renders_valid_inputs_despite_a_bad_path() {
        // The regression zi4q targets: one unexpandable path must not discard the
        // valid files. Expand a real file alongside a missing path, render the
        // valid one, and record the bad path as a per-file failure (as the CLI
        // does under --continue-on-error).
        let dir = fresh_dir("continue-on-error");
        let good = dir.join("good.md");
        std::fs::write(&good, "# ok").unwrap();
        let missing = dir.join("missing.md");

        let expanded = expand_inputs(&[good.clone(), missing.clone()]);
        assert_eq!(expanded.inputs, vec![good.clone()]);
        assert_eq!(expanded.errors.len(), 1);

        let plan = BatchPlan {
            inputs: expanded.inputs,
            format: OutputFormat::Html,
            out_dir: Some(dir.join("out")),
        };
        let mut receipt = run_batch_blocking(plan, &throughput_opts()).unwrap();
        assert_eq!(receipt.ok_count(), 1, "the valid file still rendered");

        // Mirror the CLI: append unexpandable paths as per-file failures.
        for e in &expanded.errors {
            receipt
                .files
                .push(FileEntry::expansion_failure(&e.path, e.message.clone()));
        }
        assert_eq!(receipt.ok_count(), 1);
        assert_eq!(receipt.failed_count(), 1);
        let failed = receipt
            .files
            .iter()
            .find(|f| f.status == FileStatus::Failed)
            .unwrap();
        assert_eq!(failed.input, missing);
        assert!(failed.error.as_deref().unwrap().contains("cannot read"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_markdown_matches_extensions_case_insensitively() {
        assert!(is_markdown(Path::new("doc.md")));
        assert!(is_markdown(Path::new("doc.MD")));
        assert!(is_markdown(Path::new("notes.markdown")));
        assert!(is_markdown(Path::new("notes.MarkDown")));
        assert!(!is_markdown(Path::new("doc.txt")));
        assert!(!is_markdown(Path::new("markdown")));
        assert!(!is_markdown(Path::new("doc.mdx")));
    }

    #[test]
    fn expand_inputs_recurses_filters_and_orders() {
        let dir = fresh_dir("expand-tree");
        std::fs::create_dir_all(dir.join("sub/deep")).unwrap();
        // Included: .md and .markdown at multiple depths.
        std::fs::write(dir.join("b.md"), "b").unwrap();
        std::fs::write(dir.join("a.markdown"), "a").unwrap();
        std::fs::write(dir.join("sub/c.md"), "c").unwrap();
        std::fs::write(dir.join("sub/deep/d.markdown"), "d").unwrap();
        // Case-insensitive extensions: README.MD is still Markdown.
        std::fs::write(dir.join("E.MD"), "e").unwrap();
        std::fs::write(dir.join("sub/F.MarkDown"), "f").unwrap();
        // Excluded: wrong extension and no extension.
        std::fs::write(dir.join("notes.txt"), "ignored").unwrap();
        std::fs::write(dir.join("README"), "ignored").unwrap();
        std::fs::write(dir.join("sub/skip.rst"), "ignored").unwrap();

        let got = expand_inputs(std::slice::from_ref(&dir)).inputs;
        let names: Vec<String> = got
            .iter()
            .map(|p| {
                p.strip_prefix(&dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(
            names,
            vec![
                "E.MD",
                "a.markdown",
                "b.md",
                "sub/F.MarkDown",
                "sub/c.md",
                "sub/deep/d.markdown"
            ],
            "recursion collects only markdown, in deterministic sorted order"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_dir_depth_cap_records_error_instead_of_recursing_forever() {
        let dir = fresh_dir("expand-depth");
        std::fs::write(dir.join("deep.md"), "x").unwrap();

        let mut out = Vec::new();
        let mut errors = Vec::new();
        collect_dir_with_depth(&dir, &mut out, &mut errors, MAX_COLLECT_DIR_DEPTH - 1);
        assert_eq!(out, vec![dir.join("deep.md")]);
        assert!(errors.is_empty());

        let mut capped_out = Vec::new();
        let mut capped_errors = Vec::new();
        collect_dir_with_depth(
            &dir,
            &mut capped_out,
            &mut capped_errors,
            MAX_COLLECT_DIR_DEPTH,
        );
        assert!(
            capped_out.is_empty(),
            "capped directory should not be descended"
        );
        assert_eq!(capped_errors.len(), 1);
        assert_eq!(capped_errors[0].path, dir);
        assert!(
            capped_errors[0].message.contains("maximum depth"),
            "got {:?}",
            capped_errors[0].message
        );

        let _ = std::fs::remove_dir_all(&capped_errors[0].path);
    }

    #[cfg(unix)]
    #[test]
    fn expand_inputs_skips_directory_symlinks_during_walk() {
        let dir = fresh_dir("expand-symlink");
        std::fs::write(dir.join("real.md"), "x").unwrap();
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        // A directory symlink pointing back at the root would recurse without
        // bound if followed; the walk must skip it.
        std::os::unix::fs::symlink(&dir, dir.join("nested/loop")).unwrap();

        let got = expand_inputs(std::slice::from_ref(&dir)).inputs;
        let names: Vec<String> = got
            .iter()
            .map(|p| p.strip_prefix(&dir).unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            vec!["real.md"],
            "the directory symlink is skipped, so the walk terminates"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_records_read_failure_for_missing_input() {
        let dir = fresh_dir("read-fail");
        let missing = dir.join("ghost.md");
        // `out_dir: None` exercises the "write alongside input" branch (no
        // create-dir step) and the read of a non-existent file fails per-file.
        let plan = BatchPlan {
            inputs: vec![missing.clone()],
            format: OutputFormat::Html,
            out_dir: None,
        };
        let r = run_batch_blocking(plan, &throughput_opts()).unwrap();
        assert_eq!(r.failed_count(), 1);
        assert_eq!(r.ok_count(), 0);
        let f = &r.files[0];
        assert_eq!(f.status, FileStatus::Failed);
        assert!(f.outputs.is_empty());
        assert!(
            f.error.as_deref().unwrap().starts_with("read failed:"),
            "got {:?}",
            f.error
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_error_variants_have_distinct_messages() {
        // A cancelled runtime shard must report cancellation, not the misleading
        // "no root context" message; and a panic must not be mislabeled a timeout.
        assert_eq!(
            BatchError::Cancelled.to_string(),
            "batch cancelled before completion (timeout)"
        );
        assert_eq!(BatchError::Panicked.to_string(), "batch task panicked");
        let msgs = [
            BatchError::NoContext.to_string(),
            BatchError::Cancelled.to_string(),
            BatchError::Panicked.to_string(),
        ];
        assert_eq!(
            msgs.iter().collect::<std::collections::BTreeSet<_>>().len(),
            3,
            "each BatchError variant has a distinct message"
        );
    }

    #[test]
    fn batch_timeout_not_reached_completes_normally() {
        let dir = fresh_dir("timeout-ok");
        let input = dir.join("a.md");
        std::fs::write(&input, "# A\n\nbody").unwrap();
        let plan = BatchPlan {
            inputs: vec![input.clone()],
            format: OutputFormat::Html,
            out_dir: None,
        };
        // A generous deadline must not perturb a fast run: the --timeout watchdog
        // spins up and is reaped without ever flipping the cancel flag.
        let opts = BatchOptions {
            timeout_secs: Some(3600),
            ..throughput_opts()
        };
        let r = run_batch_blocking(plan, &opts).unwrap();
        assert!(
            !r.cancelled,
            "a fast run must not be cancelled by a long timeout"
        );
        assert_eq!(r.ok_count(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_records_create_out_dir_failure() {
        let dir = fresh_dir("outdir-fail");
        let input = dir.join("a.md");
        std::fs::write(&input, "# A").unwrap();
        // A regular file used as the output directory makes `create_dir_all` fail.
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, "i am a file, not a dir").unwrap();

        let plan = BatchPlan {
            inputs: vec![input.clone()],
            format: OutputFormat::Html,
            out_dir: Some(blocker.clone()),
        };
        let r = run_batch_blocking(plan, &throughput_opts()).unwrap();
        assert_eq!(r.failed_count(), 1);
        assert!(
            r.files[0]
                .error
                .as_deref()
                .unwrap()
                .starts_with("create out-dir failed:"),
            "got {:?}",
            r.files[0].error
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_records_render_html_failure_on_bad_font() {
        let dir = fresh_dir("html-render-fail");
        let input = dir.join("a.md");
        std::fs::write(&input, "# A").unwrap();

        let opts = BatchOptions {
            html: HtmlOptions {
                font_assets: bad_font(),
                ..HtmlOptions::default()
            },
            ..throughput_opts()
        };
        // Html-only format: covers the wants_html render-error arm and skips PDF.
        let plan = BatchPlan {
            inputs: vec![input.clone()],
            format: OutputFormat::Html,
            out_dir: Some(dir.join("out")),
        };
        let r = run_batch_blocking(plan, &opts).unwrap();
        assert_eq!(r.failed_count(), 1);
        assert!(
            r.files[0]
                .error
                .as_deref()
                .unwrap()
                .starts_with("render html failed:"),
            "got {:?}",
            r.files[0].error
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_records_render_pdf_failure_on_bad_font() {
        let dir = fresh_dir("pdf-render-fail");
        let input = dir.join("a.md");
        std::fs::write(&input, "# A").unwrap();

        let opts = BatchOptions {
            pdf: PdfOptions {
                font_assets: bad_font(),
                ..PdfOptions::default()
            },
            ..throughput_opts()
        };
        // Pdf-only format: covers the wants_pdf render-error arm and skips HTML.
        let plan = BatchPlan {
            inputs: vec![input.clone()],
            format: OutputFormat::Pdf,
            out_dir: Some(dir.join("out")),
        };
        let r = run_batch_blocking(plan, &opts).unwrap();
        assert_eq!(r.failed_count(), 1);
        assert!(
            r.files[0]
                .error
                .as_deref()
                .unwrap()
                .starts_with("render pdf failed:"),
            "got {:?}",
            r.files[0].error
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_both_render_pdf_failure_leaves_no_unrecorded_html() {
        let dir = fresh_dir("both-pdf-render-fail");
        let input = dir.join("doc.md");
        std::fs::write(&input, "# Doc").unwrap();
        let out = dir.join("out");

        let opts = BatchOptions {
            pdf: PdfOptions {
                font_assets: bad_font(),
                ..PdfOptions::default()
            },
            ..throughput_opts()
        };
        let plan = BatchPlan {
            inputs: vec![input.clone()],
            format: OutputFormat::Both,
            out_dir: Some(out.clone()),
        };
        let r = run_batch_blocking(plan, &opts).unwrap();
        assert_eq!(r.failed_count(), 1);
        assert!(r.files[0].outputs.is_empty());
        assert!(
            r.files[0]
                .error
                .as_deref()
                .unwrap()
                .starts_with("render pdf failed:"),
            "got {:?}",
            r.files[0].error
        );
        assert!(
            !out.join("doc.html").exists(),
            "Both-format render failure must not leave an unrecorded HTML file"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_records_write_html_failure_when_output_is_a_directory() {
        let dir = fresh_dir("html-write-fail");
        let input = dir.join("doc.md");
        std::fs::write(&input, "# Doc").unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        // Pre-create the would-be output file as a directory so the write fails
        // after a successful render.
        std::fs::create_dir_all(out.join("doc.html")).unwrap();

        let plan = BatchPlan {
            inputs: vec![input.clone()],
            format: OutputFormat::Html,
            out_dir: Some(out.clone()),
        };
        let r = run_batch_blocking(plan, &throughput_opts()).unwrap();
        assert_eq!(r.failed_count(), 1);
        assert!(
            r.files[0]
                .error
                .as_deref()
                .unwrap()
                .starts_with("write html failed:"),
            "got {:?}",
            r.files[0].error
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_records_write_pdf_failure_when_output_is_a_directory() {
        let dir = fresh_dir("pdf-write-fail");
        let input = dir.join("doc.md");
        std::fs::write(&input, "# Doc").unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::create_dir_all(out.join("doc.pdf")).unwrap();

        let plan = BatchPlan {
            inputs: vec![input.clone()],
            format: OutputFormat::Pdf,
            out_dir: Some(out.clone()),
        };
        let r = run_batch_blocking(plan, &throughput_opts()).unwrap();
        assert_eq!(r.failed_count(), 1);
        assert!(
            r.files[0]
                .error
                .as_deref()
                .unwrap()
                .starts_with("write pdf failed:"),
            "got {:?}",
            r.files[0].error
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_both_write_pdf_preflight_leaves_no_unrecorded_html() {
        let dir = fresh_dir("both-pdf-write-fail");
        let input = dir.join("doc.md");
        std::fs::write(&input, "# Doc").unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::create_dir_all(out.join("doc.pdf")).unwrap();

        let plan = BatchPlan {
            inputs: vec![input.clone()],
            format: OutputFormat::Both,
            out_dir: Some(out.clone()),
        };
        let r = run_batch_blocking(plan, &throughput_opts()).unwrap();
        assert_eq!(r.failed_count(), 1);
        assert!(r.files[0].outputs.is_empty());
        assert!(
            r.files[0]
                .error
                .as_deref()
                .unwrap()
                .starts_with("write pdf failed:"),
            "got {:?}",
            r.files[0].error
        );
        assert!(
            !out.join("doc.html").exists(),
            "Both-format write preflight failure must not leave unrecorded HTML"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_both_write_pdf_failure_preserves_preexisting_html() {
        let dir = fresh_dir("both-pdf-write-preserve");
        let input = dir.join("doc.md");
        std::fs::write(&input, "# Doc").unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("doc.html"), "old html").unwrap();
        std::fs::create_dir_all(out.join("doc.pdf")).unwrap();

        let plan = BatchPlan {
            inputs: vec![input.clone()],
            format: OutputFormat::Both,
            out_dir: Some(out.clone()),
        };
        let r = run_batch_blocking(plan, &throughput_opts()).unwrap();
        assert_eq!(r.failed_count(), 1);
        assert!(
            r.files[0]
                .error
                .as_deref()
                .unwrap()
                .starts_with("write pdf failed:"),
            "got {:?}",
            r.files[0].error
        );
        assert_eq!(
            std::fs::read_to_string(out.join("doc.html")).unwrap(),
            "old html",
            "preflight should fail before overwriting a pre-existing HTML output"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_refuses_to_overwrite_explicit_input_file() {
        let dir = fresh_dir("overwrite-input");
        let input = dir.join("doc.html");
        let source = "# Doc\n\nThis explicit input is not a Markdown extension.";
        std::fs::write(&input, source).unwrap();

        let plan = BatchPlan {
            inputs: vec![input.clone()],
            format: OutputFormat::Html,
            out_dir: None,
        };
        let r = run_batch_blocking(plan, &throughput_opts()).unwrap();

        assert_eq!(r.failed_count(), 1);
        assert!(r.files[0].outputs.is_empty());
        assert_eq!(r.files[0].error_kind, Some(FileErrorKind::Output));
        assert!(
            r.files[0]
                .error
                .as_deref()
                .unwrap()
                .contains("refusing to overwrite the input file"),
            "got {:?}",
            r.files[0].error
        );
        assert_eq!(
            std::fs::read_to_string(&input).unwrap(),
            source,
            "batch render must leave the explicit input untouched"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_fails_later_input_on_output_collision() {
        // Two inputs in distinct subdirs share a flat output name under one
        // `--out-dir`. With a single worker both indices land on the same shard,
        // so the in-worker collision-refusal arm runs: the earliest input keeps
        // the output and the later one is failed, never silently overwritten.
        let dir = fresh_dir("collision");
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        std::fs::write(dir.join("a/doc.md"), "# from a").unwrap();
        std::fs::write(dir.join("b/doc.md"), "# from b").unwrap();

        let inputs = expand_inputs(std::slice::from_ref(&dir)).inputs;
        assert_eq!(inputs.len(), 2);
        let out = dir.join("out");
        let plan = BatchPlan {
            inputs: inputs.clone(),
            format: OutputFormat::Html,
            out_dir: Some(out.clone()),
        };
        let r = run_batch_blocking(plan, &throughput_opts()).unwrap();

        assert_eq!(r.ok_count(), 1, "earliest input keeps the output");
        assert_eq!(
            r.failed_count(),
            1,
            "later collision refused, not overwritten"
        );
        assert_eq!(r.files[0].status, FileStatus::Ok);
        assert_eq!(r.files[1].status, FileStatus::Failed);
        assert!(
            r.files[1]
                .error
                .as_deref()
                .unwrap()
                .contains("collides with earlier input"),
            "got {:?}",
            r.files[1].error
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_refuses_oversized_input_without_loading_it_whole() {
        // A file larger than `max_input_bytes` must be recorded as a failed entry
        // (via the take-bounded read) rather than loaded into memory, so a batch
        // over a large tree cannot exhaust RAM. Smaller files still render.
        let dir = fresh_dir("maxbytes");
        std::fs::write(dir.join("a_small.md"), "# hi").unwrap();
        std::fs::write(dir.join("b_large.md"), "x".repeat(100)).unwrap();

        let inputs = expand_inputs(std::slice::from_ref(&dir)).inputs;
        assert_eq!(inputs.len(), 2);
        let plan = BatchPlan {
            inputs,
            format: OutputFormat::Html,
            out_dir: Some(dir.join("out")),
        };
        let opts = BatchOptions {
            max_input_bytes: 16,
            ..throughput_opts()
        };
        let r = run_batch_blocking(plan, &opts).unwrap();

        assert_eq!(r.files[0].status, FileStatus::Ok, "small file renders");
        assert_eq!(
            r.files[1].status,
            FileStatus::Failed,
            "oversized file refused"
        );
        assert!(
            r.files[1]
                .error
                .as_deref()
                .unwrap()
                .contains("larger than --max-input-bytes"),
            "got {:?}",
            r.files[1].error
        );
        // Refusing a file is a per-file failure, not a whole-run cancellation.
        assert!(!r.cancelled, "size refusal must not mark the run cancelled");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // -----------------------------------------------------------------------
    // Receipt selectors and error-kind plumbing
    // -----------------------------------------------------------------------

    #[test]
    fn file_error_kind_selectors_are_stable() {
        // These strings are the machine-readable `error_kind` values in the
        // receipt JSON; changing any of them is a schema break.
        assert_eq!(FileErrorKind::Input.as_str(), "input");
        assert_eq!(FileErrorKind::Output.as_str(), "output");
        assert_eq!(FileErrorKind::Render.as_str(), "render");
    }

    #[test]
    fn first_failure_kind_picks_first_failed_entry_in_receipt_order() {
        let mut receipt = BatchReceipt {
            format: OutputFormat::Html,
            mode: BatchMode::Throughput,
            workers: 1,
            queue_depth: 2,
            files: vec![
                FileEntry::skipped(Path::new("skipped.md")),
                failed(
                    Path::new("out.md"),
                    FileErrorKind::Output,
                    "write html failed: denied".to_string(),
                ),
                failed(
                    Path::new("render.md"),
                    FileErrorKind::Render,
                    "render html failed: boom".to_string(),
                ),
            ],
            cancelled: false,
        };
        assert_eq!(
            receipt.first_failure_kind(),
            Some(FileErrorKind::Output),
            "the FIRST failure in receipt order decides the strict-mode exit code"
        );

        receipt.files.remove(1);
        assert_eq!(receipt.first_failure_kind(), Some(FileErrorKind::Render));

        receipt.files.retain(|f| f.status != FileStatus::Failed);
        assert_eq!(
            receipt.first_failure_kind(),
            None,
            "a receipt without failures has no failure kind"
        );

        // A failed entry without a recorded kind yields no kind (the strict
        // caller then falls back to the generic render exit code).
        receipt.files.push(FileEntry {
            input: PathBuf::from("legacy.md"),
            status: FileStatus::Failed,
            outputs: Vec::new(),
            error: Some("unclassified".to_string()),
            error_kind: None,
        });
        assert_eq!(receipt.first_failure_kind(), None);
    }

    // -----------------------------------------------------------------------
    // Output-key and lexical-path edges
    // -----------------------------------------------------------------------

    #[cfg(unix)]
    #[test]
    fn output_key_handles_bare_and_root_parent_inputs() {
        // A bare file name has an empty parent identity: the key is just the
        // stem, with no separator prefixed.
        assert_eq!(output_key(Path::new("doc.md"), None).0, "doc");
        // A root-parent input's directory identity already ends with '/', so
        // no second separator is inserted before the stem.
        assert_eq!(output_key(Path::new("/doc.md"), None).0, "/doc");
    }

    #[test]
    fn normalize_lexical_path_cannot_escape_the_root() {
        // `..` applied to the filesystem root stays at the root instead of
        // accumulating phantom parent components.
        assert_eq!(
            normalize_lexical_path(Path::new("/../out")),
            PathBuf::from("/out")
        );
        assert_eq!(
            normalize_lexical_path(Path::new("/a/../../out")),
            PathBuf::from("/out")
        );
    }

    // -----------------------------------------------------------------------
    // Auto image-asset destination filtering
    // -----------------------------------------------------------------------

    #[cfg(unix)]
    #[test]
    fn auto_pdf_image_path_accepts_only_safe_relative_supported_images() {
        let base = Path::new("/base");
        // Accepted: relative PNG/SVG/GIF destinations, with any query/fragment
        // stripped and `./` segments tolerated.
        assert_eq!(
            auto_pdf_image_path("img.png", base),
            Some(PathBuf::from("/base/img.png"))
        );
        assert_eq!(
            auto_pdf_image_path("./sub/pic.svg?width=2#frag", base),
            Some(PathBuf::from("/base/sub/pic.svg"))
        );
        assert_eq!(
            auto_pdf_image_path("photo.gif", base),
            Some(base.join("photo.gif"))
        );
        // Rejected: empty (or fragment-only), protocol-relative, backslashed,
        // schemed, absolute, unsupported-extension, and parent-escaping
        // destinations never map to a local file.
        assert_eq!(auto_pdf_image_path("", base), None);
        assert_eq!(auto_pdf_image_path("   ", base), None);
        assert_eq!(auto_pdf_image_path("#fragment-only", base), None);
        assert_eq!(auto_pdf_image_path("//cdn.example.com/img.png", base), None);
        assert_eq!(auto_pdf_image_path("dir\\img.png", base), None);
        assert_eq!(
            auto_pdf_image_path("https://example.com/img.png", base),
            None
        );
        assert_eq!(auto_pdf_image_path("/etc/img.png", base), None);
        assert_eq!(auto_pdf_image_path("photo.webp", base), None);
        assert_eq!(auto_pdf_image_path("../escape.png", base), None);
        // JPEGs are supported local assets (embedded via /DCTDecode).
        assert_eq!(
            auto_pdf_image_path("photo.jpg", base),
            Some(base.join("photo.jpg"))
        );
    }

    #[test]
    fn has_uri_scheme_detects_schemes_only_before_the_first_separator() {
        assert!(has_uri_scheme("https://example.com/a.png"));
        assert!(has_uri_scheme("mailto:someone@example.com"));
        assert!(has_uri_scheme("a+b-c.d:rest"));
        // A colon after the first path separator is not a scheme.
        assert!(!has_uri_scheme("dir/with:colon.png"));
        assert!(!has_uri_scheme("no-scheme.png"));
        // Schemes must start with an ASCII letter and stay alphanumeric/+/-/.
        assert!(!has_uri_scheme("1http://example.com"));
        assert!(!has_uri_scheme(":no-scheme"));
        assert!(!has_uri_scheme("we!rd:thing"));
        assert!(!has_uri_scheme(""));
    }

    #[test]
    fn supported_pdf_image_extensions_are_png_svg_jpeg_gif_case_insensitive() {
        assert!(has_supported_pdf_image_extension(Path::new("a.png")));
        assert!(has_supported_pdf_image_extension(Path::new("a.PNG")));
        assert!(has_supported_pdf_image_extension(Path::new("a.Svg")));
        assert!(has_supported_pdf_image_extension(Path::new("a.jpg")));
        assert!(has_supported_pdf_image_extension(Path::new("a.JPEG")));
        assert!(has_supported_pdf_image_extension(Path::new("a.gif")));
        assert!(has_supported_pdf_image_extension(Path::new("a.GIF")));
        assert!(!has_supported_pdf_image_extension(Path::new("a.bmp")));
        assert!(!has_supported_pdf_image_extension(Path::new("noext")));
    }

    #[test]
    fn auto_image_assets_skip_inputs_whose_parent_cannot_canonicalize() {
        // The input's parent directory does not exist, so base-dir
        // canonicalization fails and asset loading is skipped wholesale
        // (returning Ok so the render itself still proceeds without assets).
        let doc = parse_markdown("![x](pic.svg)\n");
        let mut assets = Vec::new();
        let input = Path::new("/fmd-batch-test-does-not-exist/doc.md");
        append_auto_image_assets_for_input(input, &doc, &mut assets, "HTML", 1024, &mut Vec::new())
            .unwrap();
        assert!(
            assets.is_empty(),
            "no asset can be loaded without a base dir"
        );
    }

    #[test]
    fn batch_html_embeds_local_svg_and_ignores_unsafe_destinations() {
        let dir = fresh_dir("auto-image");
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"></svg>";
        std::fs::write(dir.join("pic.svg"), svg).unwrap();
        // A directory carrying an image extension: resolvable on disk, but not
        // a regular file, so it must not be loaded.
        std::fs::create_dir_all(dir.join("imgdir.png")).unwrap();
        let md = concat!(
            "![empty]()\n\n",
            "*![em](pic.svg)*\n\n",
            "**![inline](pic.svg)**\n\n",
            "~~![st](pic.svg)~~\n\n",
            "[![badge](pic.svg)](https://example.com)\n\n",
            "![remote](https://example.com/x.png)\n\n",
            "![missing](nope.svg)\n\n",
            "![notafile](imgdir.png)\n",
        );
        std::fs::write(dir.join("doc.md"), md).unwrap();

        let out = dir.join("out");
        let plan = BatchPlan {
            inputs: vec![dir.join("doc.md")],
            format: OutputFormat::Html,
            out_dir: Some(out.clone()),
        };
        let r = run_batch_blocking(plan, &throughput_opts()).unwrap();
        assert_eq!(r.ok_count(), 1, "render failed: {:?}", r.files[0].error);
        assert_eq!(r.files[0].outputs.len(), 1);

        let html = std::fs::read_to_string(out.join("doc.html")).unwrap();
        assert_eq!(
            html.matches("data:image/svg+xml;base64,").count(),
            4,
            "every pic.svg reference (inside emphasis, strong, strikethrough, \
             and a link) embeds the single auto-loaded asset"
        );
        assert!(
            html.contains("src=\"https://example.com/x.png\""),
            "remote destinations stay untouched"
        );
        assert!(
            html.contains("src=\"nope.svg\""),
            "missing local files stay untouched"
        );
        assert!(
            html.contains("src=\"imgdir.png\""),
            "a directory named like an image stays untouched"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn batch_html_refuses_symlinked_image_that_escapes_the_input_dir() {
        let root = fresh_dir("image-escape");
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
        std::fs::write(root.join("outside.svg"), svg).unwrap();
        // In-tree name, out-of-tree target: the canonicalized path escapes the
        // input's directory, so the asset must NOT be auto-loaded.
        std::os::unix::fs::symlink(root.join("outside.svg"), docs.join("alias.svg")).unwrap();
        std::fs::write(docs.join("doc.md"), "![a](alias.svg)\n").unwrap();

        let out = root.join("out");
        let plan = BatchPlan {
            inputs: vec![docs.join("doc.md")],
            format: OutputFormat::Html,
            out_dir: Some(out.clone()),
        };
        let r = run_batch_blocking(plan, &throughput_opts()).unwrap();
        assert_eq!(r.ok_count(), 1, "render failed: {:?}", r.files[0].error);
        let html = std::fs::read_to_string(out.join("doc.html")).unwrap();
        assert!(
            !html.contains("data:image/"),
            "an asset escaping the input dir must not be embedded"
        );
        assert!(
            html.contains("src=\"alias.svg\""),
            "the destination is left exactly as written"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn batch_html_fails_input_when_auto_image_asset_exceeds_limit() {
        let dir = fresh_dir("oversize-image-html");
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"></svg>";
        std::fs::write(dir.join("pic.svg"), svg).unwrap();
        std::fs::write(dir.join("doc.md"), "![p](pic.svg)\n").unwrap();

        let out = dir.join("out");
        let plan = BatchPlan {
            inputs: vec![dir.join("doc.md")],
            format: OutputFormat::Html,
            out_dir: Some(out.clone()),
        };
        let opts = BatchOptions {
            max_pdf_image_bytes: 8,
            ..throughput_opts()
        };
        let r = run_batch_blocking(plan, &opts).unwrap();
        assert_eq!(r.failed_count(), 1);
        assert_eq!(r.files[0].error_kind, Some(FileErrorKind::Input));
        let err = r.files[0].error.as_deref().unwrap();
        assert!(
            err.starts_with("auto HTML image asset pic.svg"),
            "got {err:?}"
        );
        assert!(
            err.contains("exceeds --max-pdf-image-bytes 8"),
            "got {err:?}"
        );
        assert!(
            !out.join("doc.html").exists(),
            "a refused asset must fail the file before any output is written"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_pdf_fails_input_when_auto_image_asset_exceeds_limit() {
        let dir = fresh_dir("oversize-image-pdf");
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"></svg>";
        std::fs::write(dir.join("pic.svg"), svg).unwrap();
        std::fs::write(dir.join("doc.md"), "![p](pic.svg)\n").unwrap();

        let out = dir.join("out");
        let plan = BatchPlan {
            inputs: vec![dir.join("doc.md")],
            format: OutputFormat::Pdf,
            out_dir: Some(out.clone()),
        };
        let opts = BatchOptions {
            max_pdf_image_bytes: 8,
            ..throughput_opts()
        };
        let r = run_batch_blocking(plan, &opts).unwrap();
        assert_eq!(r.failed_count(), 1);
        assert_eq!(r.files[0].error_kind, Some(FileErrorKind::Input));
        let err = r.files[0].error.as_deref().unwrap();
        assert!(
            err.starts_with("auto PDF image asset pic.svg"),
            "got {err:?}"
        );
        assert!(
            err.contains("exceeds --max-pdf-image-bytes 8"),
            "got {err:?}"
        );
        assert!(
            !out.join("doc.pdf").exists(),
            "a refused asset must fail the file before any output is written"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    // -----------------------------------------------------------------------
    // Expansion and write failure arms
    // -----------------------------------------------------------------------

    #[cfg(unix)]
    #[test]
    fn expand_inputs_records_unreadable_subdirectory_and_keeps_siblings() {
        use std::os::unix::fs::PermissionsExt;
        let dir = fresh_dir("expand-unreadable");
        std::fs::write(dir.join("ok.md"), "# ok").unwrap();
        let locked = dir.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("hidden.md"), "# hidden").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root bypasses permission bits; pin whichever behavior this process
        // can actually observe (CI runs unprivileged, hitting the error arm).
        let unreadable = std::fs::read_dir(&locked).is_err();

        let got = expand_inputs(std::slice::from_ref(&dir));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        if unreadable {
            assert_eq!(got.inputs, vec![dir.join("ok.md")], "siblings still expand");
            assert_eq!(got.errors.len(), 1, "one error for the unreadable dir");
            assert_eq!(got.errors[0].path, locked);
            assert!(
                got.errors[0].message.starts_with("cannot read directory:"),
                "got {:?}",
                got.errors[0].message
            );
        } else {
            assert_eq!(
                got.inputs.len(),
                2,
                "a privileged run reads through the permission bits"
            );
            assert!(got.errors.is_empty());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn batch_records_staged_write_failure_in_readonly_directory() {
        use std::os::unix::fs::PermissionsExt;
        let dir = fresh_dir("readonly-out");
        let input = dir.join("doc.md");
        std::fs::write(&input, "# Doc").unwrap();
        // Drop the directory write bit AFTER the input exists: the render and
        // the is-dir/same-file preflights succeed, and the failure surfaces
        // from `write_outputs_staged` when it cannot create its temp file.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let readonly = std::fs::write(dir.join(".probe"), b"x").is_err();
        if !readonly {
            let _ = std::fs::remove_file(dir.join(".probe"));
        }

        let plan = BatchPlan {
            inputs: vec![input.clone()],
            format: OutputFormat::Html,
            out_dir: None,
        };
        let r = run_batch_blocking(plan, &throughput_opts()).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        if readonly {
            assert_eq!(r.failed_count(), 1);
            assert_eq!(r.files[0].error_kind, Some(FileErrorKind::Output));
            assert!(r.files[0].outputs.is_empty());
            let err = r.files[0].error.as_deref().unwrap();
            assert!(err.starts_with("write html failed:"), "got {err:?}");
            assert!(
                !dir.join("doc.html").exists(),
                "the failed staged write must leave no output file"
            );
        } else {
            // A privileged run cannot be blocked by permission bits.
            assert_eq!(r.ok_count(), 1);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    // -----------------------------------------------------------------------
    // Watchdog and runtime-boundary arms
    // -----------------------------------------------------------------------

    #[test]
    fn batch_timeout_zero_is_disabled_not_instant_cancellation() {
        let dir = fresh_dir("timeout-zero");
        std::fs::write(dir.join("a.md"), "# a").unwrap();
        let plan = BatchPlan {
            inputs: vec![dir.join("a.md")],
            format: OutputFormat::Html,
            out_dir: Some(dir.join("out")),
        };
        let opts = BatchOptions {
            timeout_secs: Some(0),
            ..throughput_opts()
        };
        let r = run_batch_blocking(plan, &opts).unwrap();
        assert!(
            !r.cancelled,
            "--timeout 0 disables the watchdog rather than cancelling at once"
        );
        assert_eq!(r.ok_count(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    fn fifo_timeout_run(
        preflight_delay: std::time::Duration,
        render_delay: std::time::Duration,
    ) -> (PathBuf, BatchReceipt, bool) {
        use std::io::Write as _;

        let dir = fresh_dir("timeout-fires");
        let fifo = dir.join("a_slow.md");
        let render_fifo = dir.join("render-stage.md");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .arg(&render_fifo)
            .status()
            .expect("spawn mkfifo");
        assert!(status.success(), "mkfifo must succeed");
        std::fs::write(dir.join("b.md"), "# b").unwrap();
        std::fs::write(dir.join("c.md"), "# c").unwrap();

        let (render_opened, render_reader) = std::sync::mpsc::channel();
        let writer = std::thread::spawn({
            let fifo = fifo.clone();
            let preflight_fifo = dir.join("preflight-stage.md");
            move || {
                // Opening the writer waits for the preflight reader. Move that
                // live FIFO aside before publishing the distinct render FIFO:
                // reopening the same pipe could feed both writes to preflight.
                let mut preflight = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
                std::fs::rename(&fifo, preflight_fifo).unwrap();
                std::fs::rename(render_fifo, &fifo).unwrap();
                std::thread::sleep(preflight_delay);
                preflight.write_all(b"# slow\n").unwrap();
                drop(preflight);

                // This open waits for the actual render read, or the test's
                // drain below when cancellation correctly prevents that read.
                let mut rendering = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
                render_opened.send(()).unwrap();
                std::thread::sleep(render_delay);
                rendering.write_all(b"# slow\n").unwrap();
            }
        });

        let out = dir.join("out");
        let plan = BatchPlan {
            inputs: vec![fifo.clone(), dir.join("b.md"), dir.join("c.md")],
            format: OutputFormat::Html,
            out_dir: Some(out),
        };
        let opts = BatchOptions {
            timeout_secs: Some(1),
            ..throughput_opts()
        };
        let r = run_batch_blocking(plan, &opts).unwrap();
        let render_started = render_reader.try_recv().is_ok();
        if !render_started {
            // Release an unopened writer regardless of the receipt's status:
            // a regressed producer might consume only the preflight pipe yet
            // report success. Capture the phase before this test-only drain.
            assert_eq!(std::fs::read(&fifo).unwrap(), b"# slow\n");
        }
        writer.join().unwrap();
        (dir, r, render_started)
    }

    #[cfg(unix)]
    #[test]
    fn batch_timeout_fires_mid_run_and_skips_remaining_inputs() {
        // The overwrite-protection preflight must finish before the delayed
        // render read begins. Keep the original 1 s deadline and 1400 ms delay;
        // the in-progress file completes and all later inputs are skipped.
        let (dir, r, render_started) = fifo_timeout_run(
            std::time::Duration::ZERO,
            std::time::Duration::from_millis(1400),
        );
        let out = dir.join("out");

        assert!(render_started, "deadline must fire during the render read");
        assert!(
            r.cancelled,
            "the fired deadline must mark the run cancelled"
        );
        assert_eq!(
            r.files[0].status,
            FileStatus::Ok,
            "the in-flight file runs to completion: {:?}",
            r.files[0].error
        );
        assert_eq!(r.files[1].status, FileStatus::Skipped);
        assert_eq!(r.files[2].status, FileStatus::Skipped);
        assert_eq!(r.ok_count(), 1);
        assert_eq!(r.skipped_count(), 2);
        assert_eq!(r.failed_count(), 0);
        assert!(
            out.join("a_slow.html").exists(),
            "the completed file's output is committed"
        );
        assert!(
            !out.join("b.html").exists() && !out.join("c.html").exists(),
            "skipped inputs must not be rendered"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn batch_timeout_during_preflight_skips_every_unstarted_input() {
        // Preflight is part of the timeout budget too. A deadline that fires
        // here must prevent every render, including the first file.
        let (dir, r, render_started) = fifo_timeout_run(
            std::time::Duration::from_millis(1400),
            std::time::Duration::ZERO,
        );
        assert!(
            !render_started,
            "preflight cancellation must prevent rendering"
        );
        assert!(r.cancelled);
        assert_eq!(r.ok_count(), 0);
        assert_eq!(r.skipped_count(), 3);
        assert_eq!(r.failed_count(), 0);
        assert!(
            r.files
                .iter()
                .all(|entry| entry.status == FileStatus::Skipped)
        );
        assert!(
            !dir.join("out").exists(),
            "preflight must not publish output"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_batch_reports_no_context_without_a_runtime_handle() {
        // A live Cx moved to a plain OS thread passes the boundary checkpoint,
        // but `Runtime::current_handle()` is thread-local, so the spawn path
        // must refuse with BatchError::NoContext instead of panicking or
        // hanging. The refusal happens on the first poll (before any worker
        // exists), so one manual poll with a no-op waker drives it
        // deterministically.
        use std::future::Future as _;
        let runtime = RuntimeBuilder::current_thread().build().unwrap();
        let err = runtime.block_on(async {
            let cx = Cx::current().expect("block_on installs a root Cx");
            std::thread::spawn(move || {
                let plan = BatchPlan {
                    inputs: vec![PathBuf::from("never-read.md")],
                    format: OutputFormat::Html,
                    out_dir: None,
                };
                let opts = throughput_opts();
                let budget = WorkerBudget {
                    workers: 1,
                    queue_depth: 2,
                };
                let mut fut = Box::pin(render_batch(&cx, plan, &opts, budget));
                let mut task_cx = std::task::Context::from_waker(std::task::Waker::noop());
                match fut.as_mut().poll(&mut task_cx) {
                    std::task::Poll::Ready(Outcome::Err(e)) => e,
                    std::task::Poll::Ready(_) => panic!("expected Err(NoContext) outcome"),
                    std::task::Poll::Pending => panic!("NoContext must be immediate, not pending"),
                }
            })
            .join()
            .expect("off-runtime poll thread must not panic")
        });
        assert!(
            matches!(err, BatchError::NoContext),
            "got {err:?} instead of NoContext"
        );
        assert_eq!(err.to_string(), "runtime did not provide a root context");
    }
}
