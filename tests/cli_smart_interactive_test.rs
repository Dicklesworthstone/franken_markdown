//! Editable HTML must not lose requested smart punctuation after an edit.
#![cfg(feature = "cli")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
const SOURCE: &str = "# A--B\n\nHe said \"yes\"---again...\n";

fn scratch() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "fmd-smart-interactive-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fmd"));
    command.env_remove("SOURCE_DATE_EPOCH");
    command
}

fn refused(output: &Output) {
    assert_eq!(output.status.code(), Some(64), "{output:?}");
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("unsupported_target_option"), "{error}");
    assert!(
        error.contains("--smart-punctuation cannot be used with interactive HTML"),
        "{error}"
    );
    assert!(error.contains("static document"), "{error}");
    assert!(error.contains("--smart-punctuation=false"), "{error}");
}

#[test]
fn all_interactive_spellings_refuse_before_source_and_resource_reads() {
    let root = scratch();
    for switches in [
        vec!["--interactive-html"],
        vec!["--self-hosting"],
        vec!["--to", "interactive-html"],
    ] {
        refused(
            &command()
                .args(["--no-config", "--json", "--smart-punctuation"])
                .args(switches)
                .arg(root.join("missing.md"))
                .arg("--css")
                .arg(root.join("missing.css"))
                .args(["--pdf-font", "body-regular=missing.ttf", "--out", "-"])
                .output()
                .unwrap(),
        );
    }
}

#[test]
fn rejected_companion_outputs_preserve_source_and_every_previous_edition() {
    let root = scratch();
    let input = root.join("source.md");
    std::fs::write(&input, SOURCE).unwrap();
    let output = root.join("edition.html");
    for ext in ["html", "pdf", "epub", "svg"] {
        std::fs::write(output.with_extension(ext), ext).unwrap();
    }
    for target in ["both", "pdf", "epub", "svg"] {
        refused(
            &command()
                .args([
                    "--no-config",
                    "--json",
                    "--smart-punctuation",
                    "--interactive-html",
                ])
                .args(["--to", target])
                .arg(&input)
                .arg("--out")
                .arg(&output)
                .output()
                .unwrap(),
        );
        assert_eq!(std::fs::read_to_string(&input).unwrap(), SOURCE);
        for ext in ["html", "pdf", "epub", "svg"] {
            assert_eq!(
                std::fs::read_to_string(output.with_extension(ext)).unwrap(),
                ext
            );
        }
    }
}

#[test]
fn configured_transform_is_refused_and_explicit_false_or_no_config_keeps_editing_available() {
    let root = scratch();
    let config = root.join("config");
    std::fs::write(&config, "smart_punctuation=true\n").unwrap();
    let args = [
        "--json",
        "--text",
        SOURCE,
        "--interactive-html",
        "--out",
        "-",
    ];
    refused(
        &command()
            .env("FMD_CONFIG", &config)
            .args(args)
            .output()
            .unwrap(),
    );
    for override_arg in ["--smart-punctuation=false", "--no-config"] {
        let result = command()
            .env("FMD_CONFIG", &config)
            .arg(override_arg)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let html = String::from_utf8(result.stdout).unwrap();
        assert!(html.contains("fmd-raw-source"));
        assert!(html.contains("A--B"));
        assert!(!html.contains("A–B"));
    }
}

#[test]
fn watch_refuses_explicit_and_inherited_transforms_before_measurement() {
    let root = scratch();
    let input = root.join("source.md");
    let output = root.join("last-good.html");
    let config = root.join("config");
    std::fs::write(&input, SOURCE).unwrap();
    std::fs::write(&output, "previous edition").unwrap();
    std::fs::write(&config, "smart_punctuation=true\n").unwrap();
    for inherited in [false, true] {
        let mut run = command();
        if inherited {
            run.env("FMD_CONFIG", &config);
        } else {
            run.arg("--no-config");
        }
        run.args([
            "watch",
            "--json",
            "--to",
            "interactive-html",
            "--measure",
            "1",
        ]);
        if !inherited {
            run.arg("--smart-punctuation");
        }
        refused(&run.arg(&input).arg("--out").arg(&output).output().unwrap());
        assert_eq!(std::fs::read_to_string(&input).unwrap(), SOURCE);
        assert_eq!(
            std::fs::read_to_string(&output).unwrap(),
            "previous edition"
        );
    }
}

#[test]
fn watch_explicit_false_overrides_the_configured_transform() {
    let root = scratch();
    let input = root.join("source.md");
    let output = root.join("editable.html");
    let config = root.join("config");
    std::fs::write(&input, SOURCE).unwrap();
    std::fs::write(&config, "smart_punctuation=true\n").unwrap();
    let result = command()
        .env("FMD_CONFIG", &config)
        .args([
            "watch",
            "--json",
            "--to",
            "interactive-html",
            "--smart-punctuation=false",
            "--measure",
            "1",
            "--interval",
            "1",
        ])
        .arg(&input)
        .arg("--out")
        .arg(&output)
        .output()
        .unwrap();
    // Measurement returns 1 when a completed render exceeds its timing budget.
    // This regression concerns option admission, not the host's rendering speed.
    assert!(matches!(result.status.code(), Some(0 | 1)), "{result:?}");
    let diagnostics = String::from_utf8_lossy(&result.stderr);
    assert!(
        diagnostics.contains("\"event\":\"sample\""),
        "{diagnostics}"
    );
    assert!(
        diagnostics.contains("\"event\":\"measure\""),
        "{diagnostics}"
    );
    assert!(
        !diagnostics.contains("unsupported_target_option"),
        "{diagnostics}"
    );
    assert!(
        std::fs::read_to_string(&input)
            .unwrap()
            .contains("fmd-watch-measure-1")
    );
    let html = std::fs::read_to_string(&output).unwrap();
    assert!(html.contains("fmd-raw-source"));
    assert!(html.contains("A--B"));
    assert!(!html.contains("A–B"));
}
