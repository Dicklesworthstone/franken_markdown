//! Source-aware typography reaches the complete native book publication path.
#![cfg(feature = "cli")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use franken_markdown::book::{BookInput, BookParseOptions, BookRenderer, render_book_pdf};
use franken_markdown::{HtmlOptions, PdfOptions, Profile};

const START: &str = "# Start\n\n[First heading](target.md#a-b) and [second heading](target.md#ab).\n\n{{#include parts/shared.md}}\n";
const TARGET: &str = "# A--B\n\nFirst target.\n\n# AB\n\nSecond target.\n";
const SHARED: &str = "He said \"it's done\"---twice... pages 3--5, a\\-\\-b and &quot;literal&quot;.\n\n`\"--raw\"` and [external](https://example.invalid/a--b?x=...).\n";

fn input(path: &str, source: &str) -> BookInput {
    BookInput {
        path: path.into(),
        source: source.into(),
    }
}

fn workspace() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "fmd-book-smart-{}-{stamp}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
    ));
    fs::create_dir_all(root.join("book/parts")).unwrap();
    fs::write(root.join("book/start.md"), START).unwrap();
    fs::write(root.join("book/target.md"), TARGET).unwrap();
    fs::write(root.join("book/parts/shared.md"), SHARED).unwrap();
    fs::write(
        root.join("book/book.toml"),
        "order=['start.md','target.md']\ninclude_only=['parts/shared.md']\n",
    )
    .unwrap();
    root
}

fn invoke(binary: &str, root: &Path, args: &[&str], config: Option<&Path>) -> Output {
    let mut command = Command::new(binary);
    command.current_dir(root).env_remove("SOURCE_DATE_EPOCH");
    if let Some(config) = config {
        command.env("FMD_CONFIG", config);
    } else {
        command.arg("--no-config");
    }
    command
        .args(["book", "book", "--json"])
        .args(args)
        .output()
        .unwrap()
}

fn fmd(root: &Path, args: &[&str], config: Option<&Path>) -> Output {
    invoke(env!("CARGO_BIN_EXE_fmd"), root, args, config)
}

fn status(output: &Output, expected: i32) {
    assert_eq!(
        output.status.code(),
        Some(expected),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn complete_editions_preserve_literals_and_navigation_with_one_shared_transform() {
    let root = workspace();
    for (name, smart) in [
        ("default", None),
        ("off", Some(false)),
        ("smart", Some(true)),
    ] {
        let mut args = vec![
            "--to",
            "all",
            "--out-dir",
            name,
            "--toc=false",
            "--pdf-page-numbers=false",
            "--deny-broken-links",
        ];
        if let Some(enabled) = smart {
            args.push(if enabled {
                "--smart-punctuation"
            } else {
                "--smart-punctuation=false"
            });
        }
        status(&fmd(&root, &args, None), 0);
    }
    for file in [
        "start.html",
        "target.html",
        "index.html",
        "~fmd-search.html",
        "search-index.json",
        "book.pdf",
        "book.epub",
    ] {
        assert_eq!(
            fs::read(root.join("default").join(file)).unwrap(),
            fs::read(root.join("off").join(file)).unwrap(),
            "explicit false changed {file}"
        );
    }
    let html = fs::read_to_string(root.join("smart/start.html")).unwrap();
    assert!(html.contains("“it’s done”—twice…"), "{html}");
    assert!(html.contains("pages 3–5, a--b"));
    assert!(html.contains("\"literal\""));
    assert!(html.contains("--raw"));
    assert!(html.contains("href=\"https://example.invalid/a--b?x=...\""));
    assert!(html.contains("href=\"target.html#ab\""));
    assert!(html.contains("href=\"target.html#ab-2\""));
    let target = fs::read_to_string(root.join("smart/target.html")).unwrap();
    assert!(target.contains("id=\"ab\""));
    assert!(target.contains("id=\"ab-2\""));
    assert!(target.contains("A–B"));
    let search = fs::read_to_string(root.join("smart/search-index.json")).unwrap();
    assert!(search.contains("A–B"));
    assert!(search.contains("“it’s done”—twice…"));
    assert!(!root.join("smart/parts__shared.html").exists());

    let renderer = BookRenderer::from_sources_with_options(
        &[input("start.md", START), input("target.md", TARGET)],
        &[input("parts/shared.md", SHARED)],
        BookParseOptions {
            profile: None,
            smart_punctuation: true,
        },
    )
    .unwrap();
    assert_eq!(
        fs::read(root.join("smart/book.pdf")).unwrap(),
        render_book_pdf(
            renderer.book(),
            &PdfOptions {
                title: Some("Start".into()),
                ..PdfOptions::default()
            }
        )
        .unwrap()
    );
    assert_eq!(
        fs::read(root.join("smart/book.epub")).unwrap(),
        franken_markdown::epub::render_book_epub(
            renderer.book(),
            &HtmlOptions {
                title: Some("Start".into()),
                ..HtmlOptions::default()
            }
        )
        .unwrap()
    );
    assert_ne!(
        fs::read(root.join("default/book.pdf")).unwrap(),
        fs::read(root.join("smart/book.pdf")).unwrap()
    );
    assert_ne!(
        fs::read(root.join("default/book.epub")).unwrap(),
        fs::read(root.join("smart/book.epub")).unwrap()
    );
    assert_eq!(
        fs::read_to_string(root.join("book/parts/shared.md")).unwrap(),
        SHARED
    );
}

#[test]
fn config_inheritance_explicit_false_and_no_config_match_document_commands() {
    let root = workspace();
    let config = root.join("config");
    fs::write(&config, "smart_punctuation=true\n").unwrap();
    for (name, flags, inherited) in [
        ("inherited", vec![], Some(config.as_path())),
        (
            "disabled",
            vec!["--smart-punctuation=false"],
            Some(config.as_path()),
        ),
        ("plain", vec![], None),
    ] {
        let mut args = vec!["--to", "html", "--out-dir", name];
        args.extend(flags);
        status(&fmd(&root, &args, inherited), 0);
    }
    let inherited = fs::read_to_string(root.join("inherited/start.html")).unwrap();
    assert!(inherited.contains("“it’s done”—twice…"));
    assert_eq!(
        fs::read(root.join("disabled/start.html")).unwrap(),
        fs::read(root.join("plain/start.html")).unwrap()
    );
    let explicit_no_config = fmd(
        &root,
        &["--no-config", "--to", "html", "--out-dir", "bypass"],
        Some(&config),
    );
    status(&explicit_no_config, 0);
    assert_eq!(
        fs::read(root.join("bypass/start.html")).unwrap(),
        fs::read(root.join("plain/start.html")).unwrap()
    );
}

#[test]
fn source_and_pdf_checks_use_the_selected_punctuation_and_authoring_profile() {
    let root = workspace();
    for binary in [
        env!("CARGO_BIN_EXE_fmd"),
        env!("CARGO_BIN_EXE_franken_markdown"),
    ] {
        for profile in [Profile::CommonMarkGfm, Profile::GfmPlus] {
            status(
                &invoke(
                    binary,
                    &root,
                    &[
                        "--check-links",
                        "--smart-punctuation",
                        "--profile",
                        profile.as_str(),
                    ],
                    None,
                ),
                0,
            );
        }
    }
    let smart = fmd(
        &root,
        &["--check-pdf", "--smart-punctuation", "--toc=false"],
        None,
    );
    status(&smart, 0);
    let report = String::from_utf8(smart.stdout).unwrap();
    assert!(
        report.contains("A–B"),
        "actual positioned PDF text must be smartened: {report}"
    );
    let plain = fmd(
        &root,
        &["--check-pdf", "--smart-punctuation=false", "--toc=false"],
        None,
    );
    status(&plain, 0);
    assert!(String::from_utf8(plain.stdout).unwrap().contains("A--B"));
    assert!(!root.join("book.pdf").exists());
    assert!(!root.join("book/book.pdf").exists());
}

#[test]
fn invalid_boolean_is_rejected_before_input_or_publication_access() {
    let root = workspace();
    fs::write(root.join("keep.epub"), b"previous edition").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_fmd"))
        .args([
            "--no-config",
            "book",
            "missing",
            "--to",
            "epub",
            "--out",
            "keep.epub",
            "--smart-punctuation=maybe",
            "--json",
        ])
        .current_dir(&root)
        .output()
        .unwrap();
    status(&output, 64);
    assert!(output.stdout.is_empty());
    assert_eq!(
        fs::read(root.join("keep.epub")).unwrap(),
        b"previous edition"
    );
}
