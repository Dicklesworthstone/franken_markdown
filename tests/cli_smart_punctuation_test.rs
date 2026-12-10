//! `--smart-punctuation` reaches render, config and verify through the CLI,
//! and `=false` on it and on `--pdf-ragged-right` overrides config.
#![cfg(feature = "cli")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::process::{Command, Output};

const SOURCE: &str =
    "He said \"it's done\"---twice... pages 3--5, a\\-\\-b, and `\"--raw\"` stays.";

fn fmd(args: &[&str], config: Option<&PathBuf>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fmd"));
    cmd.args(args).env_remove("SOURCE_DATE_EPOCH");
    match config {
        Some(path) => cmd.env("FMD_CONFIG", path),
        None => cmd.arg("--no-config"),
    };
    cmd.output().unwrap()
}

/// A PDF render with a fixed publication epoch, so equal options give equal bytes.
fn pdf(args: &[&str], config: Option<&PathBuf>) -> Vec<u8> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fmd"));
    cmd.args(["--text", "A paragraph long enough to wrap across several lines of a narrow page, so that justified and ragged settings set it differently.", "--to", "pdf", "--out", "-", "--page-size", "300x400"])
        .args(args)
        .env("SOURCE_DATE_EPOCH", "1700000000");
    match config {
        Some(path) => cmd.env("FMD_CONFIG", path),
        None => cmd.arg("--no-config"),
    };
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn config_with(name: &str, key: &str) -> PathBuf {
    let config = scratch(name).join("config");
    let set = fmd(&["config", "set", key, "true"], Some(&config));
    assert!(
        set.status.success(),
        "{}",
        String::from_utf8_lossy(&set.stderr)
    );
    config
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fmd-smart-punct-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn html(extra: &[&str], config: Option<&PathBuf>) -> String {
    let mut args = vec!["--text", SOURCE, "--out", "-"];
    args.extend_from_slice(extra);
    let out = fmd(&args, config);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn smart_punctuation_is_opt_in_and_spares_code() {
    let plain = html(&[], None);
    assert!(plain.contains("---twice..."), "default output is unchanged");

    let smart = html(&["--smart-punctuation"], None);
    assert!(
        smart.contains("\u{201C}it\u{2019}s done\u{201D}\u{2014}twice\u{2026}"),
        "{smart}"
    );
    assert!(smart.contains("pages 3\u{2013}5, a--b"), "{smart}");
    assert!(
        smart.contains("--raw"),
        "code spans keep their source text: {smart}"
    );
}

#[test]
fn smart_punctuation_config_key_matches_the_flag() {
    let dir = scratch("config");
    let config = dir.join("config.json");
    let set = fmd(
        &["config", "set", "smart_punctuation", "true"],
        Some(&config),
    );
    assert!(
        set.status.success(),
        "{}",
        String::from_utf8_lossy(&set.stderr)
    );
    assert_eq!(
        html(&[], Some(&config)),
        html(&["--smart-punctuation"], None)
    );
}

#[test]
fn verify_accepts_the_flag_and_measures_the_smartened_text() {
    let dir = scratch("verify");
    let input = dir.join("in.md");
    std::fs::write(&input, format!("{SOURCE}\n")).unwrap();
    let input = input.to_str().unwrap();
    let plain = fmd(&["verify", input, "--json"], None);
    let smart = fmd(&["verify", input, "--json", "--smart-punctuation"], None);
    for report in [&plain, &smart] {
        assert!(
            report.status.success(),
            "{}",
            String::from_utf8_lossy(&report.stdout)
        );
    }
    assert_ne!(
        plain.stdout, smart.stdout,
        "verify lays out the smartened text"
    );
}

#[test]
fn false_on_the_flag_overrides_a_configured_true() {
    let smart = config_with("override-smart", "smart_punctuation");
    assert_eq!(
        html(&[], Some(&smart)),
        html(&["--smart-punctuation"], None)
    );
    assert_eq!(
        html(&["--smart-punctuation=false"], Some(&smart)),
        html(&[], None)
    );

    let ragged = config_with("override-ragged", "pdf_ragged_right");
    let justified = pdf(&[], None);
    let flush_left = pdf(&["--pdf-ragged-right"], None);
    assert_ne!(justified, flush_left, "the sample paragraph must differ");
    assert_eq!(pdf(&[], Some(&ragged)), flush_left);
    assert_eq!(pdf(&["--pdf-ragged-right=false"], Some(&ragged)), justified);
}

#[test]
fn interactive_html_refuses_smart_punctuation() {
    let dir = scratch("interactive");
    let out = dir.join("page.html");
    let out = out.to_str().unwrap();
    let refused = fmd(
        &[
            "--text",
            "\"x\"",
            "--interactive-html",
            "--smart-punctuation",
            "--out",
            out,
        ],
        None,
    );
    assert_eq!(refused.status.code(), Some(64));
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("--smart-punctuation cannot be used with interactive HTML"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    let smart = config_with("interactive-config", "smart_punctuation");
    let configured = fmd(
        &["--text", "x", "--interactive-html", "--out", out],
        Some(&smart),
    );
    assert_eq!(configured.status.code(), Some(64), "config counts too");
    let overridden = fmd(
        &[
            "--text",
            "x",
            "--interactive-html",
            "--smart-punctuation=false",
            "--out",
            out,
        ],
        Some(&smart),
    );
    assert!(
        overridden.status.success(),
        "{}",
        String::from_utf8_lossy(&overridden.stderr)
    );
}

#[test]
fn links_to_headings_with_dashes_keep_resolving() {
    let source = "## 2019--2020 Results\n\n# Don't Panic -- Really\n\n\
                  [a](#2019-2020-results) and [b](#dont-panic----really).\n";
    let page = {
        let out = fmd(
            &["--text", source, "--out", "-", "--smart-punctuation"],
            None,
        );
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    for href in page.split("href=\"#").skip(1) {
        let id = href.split('"').next().unwrap();
        assert!(
            page.contains(&format!("id=\"{id}\"")),
            "#{id} has no target: {page}"
        );
    }
    let dir = scratch("anchors");
    let input = dir.join("in.md");
    std::fs::write(&input, source).unwrap();
    let report = fmd(
        &[
            "verify",
            input.to_str().unwrap(),
            "--json",
            "--smart-punctuation",
        ],
        None,
    );
    let json = String::from_utf8_lossy(&report.stdout);
    assert!(!json.contains("unresolved_anchor"), "{json}");
}
