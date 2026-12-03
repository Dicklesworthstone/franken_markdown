//! `--smart-punctuation` reaches render, config and verify through the CLI.
#![cfg(feature = "cli")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::process::{Command, Output};

const SOURCE: &str = "He said \"it's done\"---twice... pages 3--5, and `\"--raw\"` stays.";

fn fmd(args: &[&str], config: Option<&PathBuf>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fmd"));
    cmd.args(args).env_remove("SOURCE_DATE_EPOCH");
    match config {
        Some(path) => cmd.env("FMD_CONFIG", path),
        None => cmd.arg("--no-config"),
    };
    cmd.output().unwrap()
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
    assert!(smart.contains("pages 3\u{2013}5"), "{smart}");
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
