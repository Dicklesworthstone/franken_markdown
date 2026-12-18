//! FrankenOS audit `#36` (UCR-19): `asupersync` batch unification, caller-owned
//! context execution, mid-batch cancellation parity, non-publication of failed
//! documents, and negative controls rejecting mismatched dependency graphs.
//!
//! Replay:
//!   cargo test --locked --test batch_asupersync_unification
//!   cargo test --locked --features batch --test batch_asupersync_unification
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

const EXPECTED_ASUPERSYNC_VERSION: &str = "0.7.0";
const EXPECTED_ASUPERSYNC_SOURCE: &str = "registry+https://github.com/rust-lang/crates.io-index";
const EXPECTED_ASUPERSYNC_CHECKSUM: &str =
    "dd9be531765145b804069bc42322f736ef5b03e73717f0ff139110126eca7bf2";

#[derive(Debug, Clone, PartialEq, Eq)]
struct LockPackage {
    name: String,
    version: String,
    source: Option<String>,
    checksum: Option<String>,
    dependencies: Vec<String>,
}

fn parse_lock_packages(lockfile: &str) -> Vec<LockPackage> {
    let mut packages = Vec::new();
    let mut current: Option<LockPackage> = None;
    let mut in_deps = false;

    for raw in lockfile.lines() {
        let line = raw.trim();
        if line == "[[package]]" {
            if let Some(pkg) = current.take() {
                packages.push(pkg);
            }
            current = Some(LockPackage {
                name: String::new(),
                version: String::new(),
                source: None,
                checksum: None,
                dependencies: Vec::new(),
            });
            in_deps = false;
            continue;
        }
        let Some(pkg) = current.as_mut() else {
            continue;
        };
        if in_deps {
            if line == "]" {
                in_deps = false;
            } else if let Some(dep) = line
                .trim_end_matches(',')
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
            {
                pkg.dependencies.push(dep.to_owned());
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("name = ") {
            pkg.name = rest.trim_matches('"').to_owned();
        } else if let Some(rest) = line.strip_prefix("version = ") {
            pkg.version = rest.trim_matches('"').to_owned();
        } else if let Some(rest) = line.strip_prefix("source = ") {
            pkg.source = Some(rest.trim_matches('"').to_owned());
        } else if let Some(rest) = line.strip_prefix("checksum = ") {
            pkg.checksum = Some(rest.trim_matches('"').to_owned());
        } else if line == "dependencies = [" {
            in_deps = true;
        }
    }
    if let Some(pkg) = current {
        packages.push(pkg);
    }
    packages
}

#[derive(Debug, PartialEq, Eq)]
enum GraphPolicyError {
    MissingAsupersync,
    DuplicateAsupersync(Vec<String>),
    UnexpectedVersion(String),
    UnexpectedSource(Option<String>),
    InvalidChecksum(Option<String>),
    ForbiddenRuntime { parent: String, runtime: String },
    CoreCrateHasRuntimeDeps(String, Vec<String>),
    RuntimeLeakedIntoDefaultProfile(String),
}

fn dep_name(dep_spec: &str) -> &str {
    dep_spec.split_whitespace().next().unwrap_or(dep_spec)
}

fn audit_ucr19_graph(manifest: &str, lockfile: &str) -> Result<(), GraphPolicyError> {
    // 1. Manifest isolation: default profile must stay runtime-free; asupersync
    //    must remain optional, default-features = false, and gated behind `batch`.
    let mut default_line = None;
    let mut asupersync_line = None;
    for raw in manifest.lines() {
        let line = raw.trim();
        if line.starts_with("default =") {
            default_line = Some(line);
        }
        if line.starts_with("asupersync =") {
            asupersync_line = Some(line);
        }
    }
    let default_line = default_line.ok_or_else(|| {
        GraphPolicyError::RuntimeLeakedIntoDefaultProfile("missing default".into())
    })?;
    if default_line.contains("batch") || default_line.contains("asupersync") {
        return Err(GraphPolicyError::RuntimeLeakedIntoDefaultProfile(
            default_line.to_owned(),
        ));
    }
    let asupersync_line = asupersync_line.ok_or(GraphPolicyError::MissingAsupersync)?;
    if !asupersync_line.contains("optional = true")
        || !asupersync_line.contains("default-features = false")
    {
        return Err(GraphPolicyError::RuntimeLeakedIntoDefaultProfile(
            asupersync_line.to_owned(),
        ));
    }

    // 2. Lockfile single-identity and native-reachable banned-runtime checks.
    //    Note: Cargo.lock is target-universal, so `asupersync`'s wasm32-only
    //    `wasm-bindgen-futures` dependency introduces a dormant `tokio` entry
    //    that is never active on native targets (`batch` is native-only) and
    //    never active on wasm32 profiles (`wasm-*` never enable `batch`).
    //    No shipped native package may ever depend on `tokio`, `async-std`, or `smol`.
    let packages = parse_lock_packages(lockfile);
    for pkg in &packages {
        if pkg.name == "wasm-bindgen-futures" {
            continue;
        }
        for dep in &pkg.dependencies {
            let name = dep_name(dep);
            if matches!(name, "tokio" | "async-std" | "smol") {
                return Err(GraphPolicyError::ForbiddenRuntime {
                    parent: pkg.name.clone(),
                    runtime: name.to_owned(),
                });
            }
        }
    }
    for core_crate in ["fmd-font", "fmd-math"] {
        if let Some(pkg) = packages.iter().find(|p| p.name == core_crate) {
            let third_party: Vec<String> = pkg
                .dependencies
                .iter()
                .filter(|d| !matches!(dep_name(d), "fmd-font" | "fmd-math"))
                .cloned()
                .collect();
            if !third_party.is_empty() {
                return Err(GraphPolicyError::CoreCrateHasRuntimeDeps(
                    core_crate.to_owned(),
                    third_party,
                ));
            }
        }
    }

    let asupersyncs: Vec<&LockPackage> =
        packages.iter().filter(|p| p.name == "asupersync").collect();
    match asupersyncs.as_slice() {
        [] => return Err(GraphPolicyError::MissingAsupersync),
        [only] => {
            if only.version != EXPECTED_ASUPERSYNC_VERSION {
                return Err(GraphPolicyError::UnexpectedVersion(only.version.clone()));
            }
            if only.source.as_deref() != Some(EXPECTED_ASUPERSYNC_SOURCE) {
                return Err(GraphPolicyError::UnexpectedSource(only.source.clone()));
            }
            if only.checksum.as_deref() != Some(EXPECTED_ASUPERSYNC_CHECKSUM) {
                return Err(GraphPolicyError::InvalidChecksum(only.checksum.clone()));
            }
        }
        many => {
            let ids = many
                .iter()
                .map(|p| {
                    format!(
                        "{} {} ({})",
                        p.name,
                        p.version,
                        p.source.as_deref().unwrap_or("path")
                    )
                })
                .collect();
            return Err(GraphPolicyError::DuplicateAsupersync(ids));
        }
    }

    Ok(())
}

#[test]
fn dependency_graph_enforces_single_ucr19_asupersync_and_rejects_mismatches() {
    let manifest = include_str!("../Cargo.toml");
    let lockfile = include_str!("../Cargo.lock");

    // Clean workspace manifest + lockfile must pass UCR-19 audit.
    assert_eq!(audit_ucr19_graph(manifest, lockfile), Ok(()));

    // Negative control 1: dual asupersync version line (0.6.2 alongside 0.7.0).
    let dual_lock = format!(
        "{lockfile}\n[[package]]\nname = \"asupersync\"\nversion = \"0.6.2\"\nsource = \"{EXPECTED_ASUPERSYNC_SOURCE}\"\nchecksum = \"e5b2e20bf4312b9fedbc06d6c7244e994119b987946f44f82a447e3bc3c9bb03\"\n"
    );
    assert!(matches!(
        audit_ucr19_graph(manifest, &dual_lock),
        Err(GraphPolicyError::DuplicateAsupersync(ref ids)) if ids.len() == 2
    ));

    // Negative control 2: alternate git source replacing crates.io registry.
    let git_lock = lockfile.replacen(
        &format!("name = \"asupersync\"\nversion = \"{EXPECTED_ASUPERSYNC_VERSION}\"\nsource = \"{EXPECTED_ASUPERSYNC_SOURCE}\""),
        &format!("name = \"asupersync\"\nversion = \"{EXPECTED_ASUPERSYNC_VERSION}\"\nsource = \"git+https://github.com/Dicklesworthstone/asupersync#deadbeef\""),
        1,
    );
    assert_eq!(
        audit_ucr19_graph(manifest, &git_lock),
        Err(GraphPolicyError::UnexpectedSource(Some(
            "git+https://github.com/Dicklesworthstone/asupersync#deadbeef".to_owned()
        )))
    );

    // Negative control 3: stale 0.6.2 version pin.
    let stale_lock = lockfile.replacen(
        &format!("name = \"asupersync\"\nversion = \"{EXPECTED_ASUPERSYNC_VERSION}\""),
        "name = \"asupersync\"\nversion = \"0.6.2\"",
        1,
    );
    assert_eq!(
        audit_ucr19_graph(manifest, &stale_lock),
        Err(GraphPolicyError::UnexpectedVersion("0.6.2".to_owned()))
    );

    // Negative control 4: banned alternate async runtime (`tokio`) wired into root crate.
    let tokio_lock = lockfile.replacen(
        "name = \"franken_markdown\"\nversion = \"0.11.1\"\ndependencies = [",
        "name = \"franken_markdown\"\nversion = \"0.11.1\"\ndependencies = [\n \"tokio\",",
        1,
    );
    assert_eq!(
        audit_ucr19_graph(manifest, &tokio_lock),
        Err(GraphPolicyError::ForbiddenRuntime {
            parent: "franken_markdown".to_owned(),
            runtime: "tokio".to_owned(),
        })
    );

    // Negative control 5: runtime leaked into default Cargo features.
    let leaked_manifest =
        manifest.replacen("default = [\"cli\"]", "default = [\"cli\", \"batch\"]", 1);
    assert!(matches!(
        audit_ucr19_graph(&leaked_manifest, lockfile),
        Err(GraphPolicyError::RuntimeLeakedIntoDefaultProfile(_))
    ));
}

#[cfg(feature = "batch")]
mod batch_runtime_acceptance {
    use asupersync::prelude::{CancelKind, Cx, Outcome, RuntimeBuilder};
    use franken_markdown::batch::{
        BatchError, BatchMode, BatchOptions, BatchPlan, FileErrorKind, FileStatus, OutputFormat,
        WorkerBudget, render_batch,
    };
    use franken_markdown::{
        HtmlOptions, PdfOptions, parse_markdown, render_html_document, render_pdf_document,
    };
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let n = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("fmd-audit36-{label}-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn deterministic_opts() -> BatchOptions {
        BatchOptions {
            html: HtmlOptions::default(),
            pdf: PdfOptions {
                metadata_epoch_seconds: Some(0),
                ..PdfOptions::default()
            },
            mode: BatchMode::Throughput,
            workers: Some(1),
            mem_budget: None,
            continue_on_error: true,
            timeout_secs: None,
            max_input_bytes: 64 * 1024 * 1024,
            max_pdf_image_bytes: 16 * 1024 * 1024,
        }
    }

    fn unwrap_receipt(
        outcome: Outcome<franken_markdown::batch::BatchReceipt, BatchError>,
    ) -> franken_markdown::batch::BatchReceipt {
        match outcome {
            Outcome::Ok(r) => r,
            Outcome::Err(e) => panic!("unexpected Outcome::Err({e:?})"),
            Outcome::Cancelled(r) => panic!("unexpected Outcome::Cancelled({r:?})"),
            Outcome::Panicked(p) => panic!("unexpected Outcome::Panicked({p:?})"),
        }
    }

    fn assert_matches_sequential(md: &str, out_dir: &Path, stem: &str, opts: &BatchOptions) {
        let doc = parse_markdown(md);
        let expected_html = render_html_document(&doc, &opts.html).unwrap().into_bytes();
        let expected_pdf = render_pdf_document(&doc, &opts.pdf).unwrap();

        let observed_html = std::fs::read(out_dir.join(format!("{stem}.html"))).unwrap();
        let observed_pdf = std::fs::read(out_dir.join(format!("{stem}.pdf"))).unwrap();

        assert_eq!(
            observed_html, expected_html,
            "batch HTML for {stem} must match sequential render byte-for-byte"
        );
        assert_eq!(
            observed_pdf, expected_pdf,
            "batch PDF for {stem} must match sequential render byte-for-byte"
        );
    }

    #[test]
    fn caller_owned_current_thread_and_multi_thread_contexts_without_parallel_executor() {
        let dir = TempDir::new("caller-cx");
        let docs = [
            ("doc_a", "# Alpha\n\n- item 1\n- item 2\n"),
            ("doc_b", "# Beta\n\n| K | V |\n| - | - |\n| x | 42 |\n"),
        ];
        let mut inputs = Vec::new();
        for (stem, body) in docs {
            let p = dir.path().join(format!("{stem}.md"));
            std::fs::write(&p, body).unwrap();
            inputs.push(p);
        }

        let opts = deterministic_opts();

        // 1. Caller-owned single-threaded runtime (no parallel executor built by fmd).
        let ct_out = dir.path().join("out-ct");
        let ct_rt = RuntimeBuilder::current_thread().build().unwrap();
        let ct_receipt = ct_rt.block_on(async {
            let cx = Cx::current().expect("current_thread block_on installs Cx");
            let plan = BatchPlan {
                inputs: inputs.clone(),
                format: OutputFormat::Both,
                out_dir: Some(ct_out.clone()),
            };
            unwrap_receipt(
                render_batch(
                    &cx,
                    plan,
                    &opts,
                    WorkerBudget {
                        workers: 1,
                        queue_depth: 2,
                    },
                )
                .await,
            )
        });
        assert!(!ct_receipt.cancelled);
        assert_eq!(ct_receipt.ok_count(), 2);
        for (stem, body) in docs {
            assert_matches_sequential(body, &ct_out, stem, &opts);
        }

        // 2. Caller-owned multi-threaded runtime.
        let mt_out = dir.path().join("out-mt");
        let mt_rt = RuntimeBuilder::multi_thread()
            .worker_threads(2)
            .build()
            .unwrap();
        let mt_receipt = mt_rt.block_on(async {
            let cx = Cx::current().expect("multi_thread block_on installs Cx");
            let plan = BatchPlan {
                inputs: inputs.clone(),
                format: OutputFormat::Both,
                out_dir: Some(mt_out.clone()),
            };
            unwrap_receipt(
                render_batch(
                    &cx,
                    plan,
                    &opts,
                    WorkerBudget {
                        workers: 2,
                        queue_depth: 4,
                    },
                )
                .await,
            )
        });
        assert!(!mt_receipt.cancelled);
        assert_eq!(mt_receipt.ok_count(), 2);
        for (stem, body) in docs {
            assert_matches_sequential(body, &mt_out, stem, &opts);
        }

        // 3. Off-runtime call with a long timeout fails immediately with NoContext
        //    before spawning any watchdog thread or executing preflight I/O.
        use std::future::Future as _;
        let err = ct_rt.block_on(async {
            let cx = Cx::current().unwrap();
            std::thread::spawn(move || {
                let mut opts_with_timeout = deterministic_opts();
                opts_with_timeout.timeout_secs = Some(3600);
                let plan = BatchPlan {
                    inputs: vec![PathBuf::from("never-read.md")],
                    format: OutputFormat::Html,
                    out_dir: None,
                };
                let mut fut = Box::pin(render_batch(
                    &cx,
                    plan,
                    &opts_with_timeout,
                    WorkerBudget {
                        workers: 1,
                        queue_depth: 2,
                    },
                ));
                let mut task_cx = std::task::Context::from_waker(std::task::Waker::noop());
                match fut.as_mut().poll(&mut task_cx) {
                    std::task::Poll::Ready(Outcome::Err(e)) => e,
                    std::task::Poll::Ready(Outcome::Ok(_)) => {
                        panic!("expected Outcome::Err(NoContext), got Ok")
                    }
                    std::task::Poll::Ready(Outcome::Cancelled(r)) => {
                        panic!("expected Outcome::Err(NoContext), got Cancelled({r:?})")
                    }
                    std::task::Poll::Ready(Outcome::Panicked(p)) => {
                        panic!("expected Outcome::Err(NoContext), got Panicked({p:?})")
                    }
                    std::task::Poll::Pending => {
                        panic!("expected immediate Ready(Outcome::Err(NoContext)), got Pending")
                    }
                }
            })
            .join()
            .unwrap()
        });
        assert!(matches!(err, BatchError::NoContext));
    }

    #[cfg(unix)]
    #[test]
    fn mid_batch_caller_cx_cancel_matches_sequential_bytes_and_drains_bounded() {
        use std::io::Write as _;

        let dir = TempDir::new("mid-cancel");
        let doc1 = "# Document 1\n\nFirst completed document with **bold** and `code`.\n";
        let doc2 = "# Document 2\n\n| Col A | Col B |\n| ----- | ----- |\n| 1     | 2     |\n";
        let doc3 = "# Document 3\n\nIn-flight document when caller Cx cancels mid-batch.\n";
        let doc4 = "# Document 4\n\nMust be skipped.\n";
        let doc5 = "# Document 5\n\nMust be skipped.\n";
        let doc6 = "# Document 6\n\nMust be skipped.\n";

        let p1 = dir.path().join("01_intro.md");
        let p2 = dir.path().join("02_tables.md");
        let p3_fifo = dir.path().join("03_gate.md");
        let p3_render_fifo = dir.path().join("03_gate_render.md");
        let p3_preflight_moved = dir.path().join("03_gate_preflight.md");
        let p4 = dir.path().join("04_after.md");
        let p5 = dir.path().join("05_more.md");
        let p6 = dir.path().join("06_tail.md");

        std::fs::write(&p1, doc1).unwrap();
        std::fs::write(&p2, doc2).unwrap();
        std::fs::write(&p4, doc4).unwrap();
        std::fs::write(&p5, doc5).unwrap();
        std::fs::write(&p6, doc6).unwrap();

        let status = std::process::Command::new("mkfifo")
            .arg(&p3_fifo)
            .arg(&p3_render_fifo)
            .status()
            .expect("spawn mkfifo");
        assert!(status.success(), "mkfifo must succeed");

        let out_dir = dir.path().join("out");
        let opts = deterministic_opts();

        // Caller-owned runtime and caller-owned Cx (never using run_batch_blocking).
        let runtime = RuntimeBuilder::multi_thread()
            .worker_threads(2)
            .build()
            .unwrap();
        let (receipt, drain_elapsed) = runtime.block_on(async {
            let cx = Cx::current().expect("block_on installs caller Cx");
            let cancel_cx = cx.clone();
            let (cancel_sent_tx, cancel_sent_rx) = std::sync::mpsc::channel();

            let p3_fifo_gate = p3_fifo.clone();
            let gate_thread = std::thread::spawn(move || {
                // Stage 1: satisfy preflight read of 03_gate.md, then swap in the render FIFO.
                let mut preflight = std::fs::OpenOptions::new()
                    .write(true)
                    .open(&p3_fifo_gate)
                    .unwrap();
                std::fs::rename(&p3_fifo_gate, &p3_preflight_moved).unwrap();
                std::fs::rename(&p3_render_fifo, &p3_fifo_gate).unwrap();
                preflight.write_all(doc3.as_bytes()).unwrap();
                drop(preflight);

                // Stage 2: wait until worker 0 reaches 03_gate.md AFTER completing
                // 01_intro.md and 02_tables.md, then cancel the caller-owned Cx
                // halfway through the batch before releasing 03_gate.md's bytes.
                let mut render_pipe = std::fs::OpenOptions::new()
                    .write(true)
                    .open(&p3_fifo_gate)
                    .unwrap();
                cancel_cx.cancel_fast(CancelKind::User);
                let _ = cancel_sent_tx.send(std::time::Instant::now());
                render_pipe.write_all(doc3.as_bytes()).unwrap();
            });

            let plan = BatchPlan {
                inputs: vec![p1, p2, p3_fifo, p4, p5, p6],
                format: OutputFormat::Both,
                out_dir: Some(out_dir.clone()),
            };
            let outcome = render_batch(
                &cx,
                plan,
                &opts,
                WorkerBudget {
                    workers: 1,
                    queue_depth: 2,
                },
            )
            .await;
            let finished_at = std::time::Instant::now();
            gate_thread.join().unwrap();
            let cancelled_at = cancel_sent_rx.recv().unwrap();
            let receipt = unwrap_receipt(outcome);
            (receipt, finished_at.saturating_duration_since(cancelled_at))
        });

        assert!(
            receipt.cancelled,
            "mid-batch caller Cx cancellation must mark receipt cancelled"
        );
        assert_eq!(receipt.ok_count(), 3, "first 3 docs complete cleanly");
        assert_eq!(receipt.skipped_count(), 3, "remaining 3 docs skipped");
        assert_eq!(receipt.failed_count(), 0);
        assert!(
            drain_elapsed < std::time::Duration::from_secs(10),
            "bounded drain after mid-batch cancellation took {drain_elapsed:?}"
        );

        for entry in &receipt.files[..3] {
            assert_eq!(entry.status, FileStatus::Ok);
            assert_eq!(entry.outputs.len(), 2);
        }
        for entry in &receipt.files[3..6] {
            assert_eq!(entry.status, FileStatus::Skipped);
            assert!(entry.outputs.is_empty());
        }

        // Byte-for-byte parity between completed batch outputs and sequential renders.
        assert_matches_sequential(doc1, &out_dir, "01_intro", &opts);
        assert_matches_sequential(doc2, &out_dir, "02_tables", &opts);
        assert_matches_sequential(doc3, &out_dir, "03_gate", &opts);

        // Skipped documents must have ZERO published outputs or stray temp files.
        for stem in ["04_after", "05_more", "06_tail"] {
            assert!(!out_dir.join(format!("{stem}.html")).exists());
            assert!(!out_dir.join(format!("{stem}.pdf")).exists());
        }
        let entries: Vec<String> = std::fs::read_dir(&out_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            entries.len(),
            6,
            "only the 6 completed outputs (.html + .pdf x 3) may exist; found {entries:?}"
        );
    }

    #[test]
    fn failed_document_is_never_published_alongside_completed_docs() {
        let dir = TempDir::new("failed-nonpub");
        let good1 = "# Good One\n\nValid markdown body.\n";
        let good2 = "# Good Two\n\nSecond valid markdown body.\n";

        let p_good1 = dir.path().join("01_good.md");
        let p_oversized = dir.path().join("02_oversized.md");
        let p_bad_pdf_target = dir.path().join("03_bad_pdf_target.md");
        let p_missing_inc = dir.path().join("04_missing_include.md");
        let p_good2 = dir.path().join("05_good_two.md");

        std::fs::write(&p_good1, good1).unwrap();
        std::fs::write(&p_oversized, "x".repeat(4096)).unwrap();
        std::fs::write(&p_bad_pdf_target, "# Should not publish HTML either\n").unwrap();
        std::fs::write(&p_missing_inc, "{{#include does-not-exist.md}}\n").unwrap();
        std::fs::write(&p_good2, good2).unwrap();

        let out_dir = dir.path().join("out");
        std::fs::create_dir_all(out_dir.join("03_bad_pdf_target.pdf")).unwrap();

        let mut opts = deterministic_opts();
        opts.max_input_bytes = 512;

        let runtime = RuntimeBuilder::multi_thread()
            .worker_threads(2)
            .build()
            .unwrap();
        let receipt = runtime.block_on(async {
            let cx = Cx::current().unwrap();
            let plan = BatchPlan {
                inputs: vec![
                    p_good1,
                    p_oversized,
                    p_bad_pdf_target,
                    p_missing_inc,
                    p_good2,
                ],
                format: OutputFormat::Both,
                out_dir: Some(out_dir.clone()),
            };
            unwrap_receipt(
                render_batch(
                    &cx,
                    plan,
                    &opts,
                    WorkerBudget {
                        workers: 2,
                        queue_depth: 4,
                    },
                )
                .await,
            )
        });

        assert!(!receipt.cancelled);
        assert_eq!(receipt.ok_count(), 2);
        assert_eq!(receipt.failed_count(), 3);
        assert_eq!(receipt.skipped_count(), 0);

        assert_eq!(receipt.files[0].status, FileStatus::Ok);
        assert_eq!(receipt.files[1].status, FileStatus::Failed);
        assert_eq!(receipt.files[1].error_kind, Some(FileErrorKind::Input));
        assert_eq!(receipt.files[2].status, FileStatus::Failed);
        assert_eq!(receipt.files[2].error_kind, Some(FileErrorKind::Output));
        assert_eq!(receipt.files[3].status, FileStatus::Failed);
        assert_eq!(receipt.files[3].error_kind, Some(FileErrorKind::Input));
        assert_eq!(receipt.files[4].status, FileStatus::Ok);

        // Completed docs match sequential output byte-for-byte.
        assert_matches_sequential(good1, &out_dir, "01_good", &opts);
        assert_matches_sequential(good2, &out_dir, "05_good_two", &opts);

        // Failed docs must never publish any file (not even sibling HTML on PDF failure).
        for idx in [1, 2, 3] {
            assert!(receipt.files[idx].outputs.is_empty());
        }
        assert!(!out_dir.join("02_oversized.html").exists());
        assert!(!out_dir.join("02_oversized.pdf").exists());
        assert!(!out_dir.join("03_bad_pdf_target.html").exists());
        assert!(!out_dir.join("04_missing_include.html").exists());
        assert!(!out_dir.join("04_missing_include.pdf").exists());
    }
}
