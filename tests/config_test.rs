//! Native config contract tests. These use `FMD_CONFIG` temp paths so the real
//! user config is never read or modified.
#![cfg(feature = "cli")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use franken_markdown::config::{CONFIG_KEYS, ConfigError, FmdConfig};
use franken_markdown::{DarkModePolicy, FontFamily, PageMargins};

fn fmd_with_config(args: &[&str], config_path: &PathBuf) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fmd"))
        .args(args)
        .env("FMD_CONFIG", config_path)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// JSON string escaping for a path expected inside a JSON envelope: the
/// envelope escapes backslashes, so raw `contains` checks fail on Windows
/// path separators. A no-op on Unix.
fn json_escaped(s: &str) -> String {
    s.replace('\\', "\\\\")
}

fn temp_file(name: &str, ext: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "fmd-config-test-{}-{}-{}.{}",
        std::process::id(),
        nanos,
        name,
        ext
    ))
}

#[test]
fn config_show_json_uses_defaults_and_env_path_when_missing() {
    let config = temp_file("missing", "conf");
    let _ = fs::remove_file(&config);
    let out = fmd_with_config(&["config", "show", "--json"], &config);

    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    let stdout = text(&out.stdout);
    assert!(stdout.contains("\"ok\":true"));
    assert!(stdout.contains("\"font\":\"sans\""));
    assert!(stdout.contains("\"theme\""));
    assert!(stdout.contains(&json_escaped(&config.display().to_string())));
}

#[test]
fn config_set_get_emoji_strategy_persists_and_is_discoverable() {
    // Peer y5i9.2 registered the key but omitted get/show/save plumbing, so
    // `fmd config get emoji_strategy` looked like an unknown key and `config set`
    // dropped the value on write. The key must round-trip through the CLI.
    let config = temp_file("emoji-strategy", "conf");
    let _ = fs::remove_file(&config);

    let get_default = fmd_with_config(&["config", "get", "emoji_strategy"], &config);
    assert!(
        get_default.status.success(),
        "default get must succeed, stderr={}",
        text(&get_default.stderr)
    );
    assert_eq!(text(&get_default.stdout).trim(), "warning");

    let set = fmd_with_config(
        &["config", "set", "emoji_strategy", "drawn", "--json"],
        &config,
    );
    assert!(set.status.success(), "stderr={}", text(&set.stderr));
    let set_out = text(&set.stdout);
    assert!(set_out.contains("\"event\":\"config_set\""));
    assert!(set_out.contains("\"value\":\"drawn\""));

    let stored = fs::read_to_string(&config).expect("set must write the config file");
    assert!(
        stored.contains("emoji_strategy=drawn"),
        "persisted file must keep the key, got {stored:?}"
    );

    let get = fmd_with_config(&["config", "get", "emoji_strategy", "--json"], &config);
    assert!(get.status.success());
    assert!(text(&get.stdout).contains("\"value\":\"drawn\""));

    let show = fmd_with_config(&["config", "show"], &config);
    assert!(show.status.success());
    assert!(
        text(&show.stdout).contains("emoji_strategy: drawn"),
        "human show must list the key, got {}",
        text(&show.stdout)
    );

    let _ = fs::remove_file(config);
}

#[test]
fn config_set_get_and_render_use_persistent_default_font() {
    let config = temp_file("font", "conf");
    let html_path = temp_file("serif", "html");
    let html_path_s = html_path.display().to_string();

    let set = fmd_with_config(&["config", "set", "font", "serif", "--json"], &config);
    assert!(set.status.success());
    assert!(text(&set.stdout).contains("\"event\":\"config_set\""));

    let get = fmd_with_config(&["config", "get", "font", "--json"], &config);
    assert!(get.status.success());
    assert!(text(&get.stdout).contains("\"value\":\"serif\""));

    let render = fmd_with_config(&["--text", "# Configured", "--out", &html_path_s], &config);
    assert!(render.status.success());
    let html = fs::read_to_string(&html_path).unwrap();
    assert!(html.contains("Source Serif 4"));

    let _ = fs::remove_file(config);
    let _ = fs::remove_file(html_path);
}

#[test]
fn no_config_ignores_persistent_default_font() {
    let config = temp_file("no-config", "conf");
    let html_path = temp_file("sans", "html");
    let html_path_s = html_path.display().to_string();

    let set = fmd_with_config(&["config", "set", "font", "serif"], &config);
    assert!(set.status.success());

    let render = fmd_with_config(
        &["--no-config", "--text", "# Repro", "--out", &html_path_s],
        &config,
    );
    assert!(render.status.success());
    let html = fs::read_to_string(&html_path).unwrap();
    assert!(!html.contains("Source Serif 4"));
    assert!(html.contains("Inter"));

    let _ = fs::remove_file(config);
    let _ = fs::remove_file(html_path);
}

#[test]
fn config_custom_css_is_used_when_render_flag_does_not_override_it() {
    let config = temp_file("css", "conf");
    let css = temp_file("style", "css");
    let html_path = temp_file("custom-css", "html");
    let html_path_s = html_path.display().to_string();

    let mut file = fs::File::create(&css).unwrap();
    file.write_all(b"body{color:#b00020}").unwrap();

    let set = fmd_with_config(
        &[
            "config",
            "set",
            "custom_css",
            &css.display().to_string(),
            "--json",
        ],
        &config,
    );
    assert!(set.status.success());

    let render = fmd_with_config(&["--text", "# CSS", "--out", &html_path_s], &config);
    assert!(render.status.success());
    let html = fs::read_to_string(&html_path).unwrap();
    assert!(html.contains("body{color:#b00020}"));
    assert!(!html.contains("--fmd-accent"));

    let _ = fs::remove_file(config);
    let _ = fs::remove_file(css);
    let _ = fs::remove_file(html_path);
}

#[test]
fn config_rejects_multiline_custom_css_values_before_serializing() {
    let config = temp_file("css-newline", "conf");
    let injected_value = "style.css\nfont=serif";

    let set = fmd_with_config(
        &["config", "set", "custom_css", injected_value, "--json"],
        &config,
    );

    assert_eq!(set.status.code(), Some(64));
    assert!(set.stdout.is_empty());
    let stderr = text(&set.stderr);
    assert!(stderr.contains("\"code\":\"usage_error\""));
    assert!(stderr.contains("custom_css path must be a single line"));
    assert!(
        !config.exists(),
        "rejected multiline values must not create a config file with injected keys"
    );
}

#[test]
fn programmatic_config_save_rejects_multiline_custom_css_values() {
    let config_path = temp_file("programmatic-css-newline", "conf");
    let cfg = FmdConfig {
        custom_css: Some(PathBuf::from("style.css\nfont=serif")),
        ..FmdConfig::default()
    };

    let err = cfg
        .save_to_path(&config_path)
        .expect_err("multiline custom_css paths must not be serializable");

    assert!(
        err.to_string()
            .contains("custom_css path must be a single line")
    );
    assert!(
        !config_path.exists(),
        "rejected programmatic config values must not create an injected config file"
    );
    assert!(
        !cfg.to_file_string().contains("font=serif"),
        "infallible config formatting must not emit injected keys"
    );
}

#[test]
fn programmatic_config_save_validates_before_creating_parent_directories() {
    let config_path = temp_file("nested-programmatic-css-newline", "conf");
    let nested_dir = config_path.with_extension("dir");
    let nested_config = nested_dir.join("config");
    let cfg = FmdConfig {
        custom_css: Some(PathBuf::from("style.css\nfont=serif")),
        ..FmdConfig::default()
    };

    let err = cfg
        .save_to_path(&nested_config)
        .expect_err("invalid values must fail before any filesystem side effects");

    assert!(
        err.to_string()
            .contains("custom_css path must be a single line")
    );
    assert!(
        !nested_dir.exists(),
        "validation must happen before creating parent directories"
    );
    assert!(
        !nested_config.exists(),
        "validation must happen before writing the config file"
    );
}

/// Run `fmd` with a precise child-process environment. `None` removes the
/// variable for the child so the parent process environment is never mutated
/// (keeping these tests race-free under cargo's parallel test runner).
fn fmd_env(args: &[&str], envs: &[(&str, Option<&str>)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fmd"));
    cmd.args(args);
    for (key, value) in envs {
        match value {
            Some(v) => {
                cmd.env(key, v);
            }
            None => {
                cmd.env_remove(key);
            }
        }
    }
    cmd.output().unwrap()
}

// ---------------------------------------------------------------------------
// In-process unit coverage for the public config API (no env, no subprocess).
// ---------------------------------------------------------------------------

#[test]
fn config_error_displays_io_and_parse_variants() {
    // A real, non-synthetic IO error: reading a directory as a file fails on
    // every supported platform. The error KIND is platform-dependent (Unix
    // reports IsADirectory; Windows maps the CreateFile failure to NotFound),
    // and this test's subject is the conversion/Display contract, not the
    // kind, so no kind is asserted.
    let dir = std::env::temp_dir();
    let io_err = fs::read_to_string(&dir).expect_err("reading a directory as a file must fail");
    let expected = io_err.to_string();
    // `From<std::io::Error>` conversion.
    let converted: ConfigError = io_err.into();
    assert!(matches!(converted, ConfigError::Io(_)));
    // `Display` for the Io variant delegates verbatim to the inner error.
    assert_eq!(converted.to_string(), expected);

    // `Display` for the Parse variant is the message verbatim.
    let parse_err = FmdConfig::parse("no-equals-here").expect_err("missing `=` must fail");
    assert!(matches!(parse_err, ConfigError::Parse(_)));
    assert_eq!(parse_err.to_string(), "line 1: expected key=value");
}

#[test]
fn parse_ignores_comments_blank_lines_and_whitespace() {
    let src = "\n   \n# a comment\n\t# indented comment\nfont = serif\n   dark_mode=off  \n";
    let cfg = FmdConfig::parse(src).expect("valid config must parse");
    assert_eq!(cfg.font, Some(FontFamily::Serif));
    assert_eq!(cfg.dark_mode, Some(DarkModePolicy::Disabled));
    assert_eq!(cfg.custom_css, None);
    assert_eq!(cfg.margins, None);
}

#[test]
fn parse_rejects_line_missing_equals_sign_with_line_number() {
    let err = FmdConfig::parse("font serif").expect_err("missing `=` is invalid");
    assert_eq!(err.to_string(), "line 1: expected key=value");
    let err2 = FmdConfig::parse("font=serif\nbroken").expect_err("missing `=` is invalid");
    assert_eq!(err2.to_string(), "line 2: expected key=value");
}

#[test]
fn parse_quoted_value_is_unquoted() {
    let cfg = FmdConfig::parse("custom_css=\"/themes/a.css\"").expect("quoted value parses");
    assert_eq!(cfg.custom_css, Some(PathBuf::from("/themes/a.css")));
}

#[test]
fn parse_custom_css_none_and_empty_clear_the_path() {
    assert_eq!(
        FmdConfig::parse("custom_css=none").unwrap().custom_css,
        None
    );
    assert_eq!(
        FmdConfig::parse("custom_css=NONE").unwrap().custom_css,
        None
    );
    assert_eq!(FmdConfig::parse("custom_css=").unwrap().custom_css, None);
    assert_eq!(FmdConfig::parse("custom_css=   ").unwrap().custom_css, None);
    assert_eq!(
        FmdConfig::parse("custom_css=/x/y.css").unwrap().custom_css,
        Some(PathBuf::from("/x/y.css"))
    );
}

#[test]
fn parse_page_size_names_and_custom_dimensions_survive_config_round_trips() {
    for (input, normalized, width, height) in [
        ("letter", "letter", 612.0, 792.0),
        (" LETTER ", "letter", 612.0, 792.0),
        ("A4", "a4", 210.0_f64 * 72.0 / 25.4, 297.0 * 72.0 / 25.4),
        ("a5", "a5", 148.0 * 72.0 / 25.4, 210.0 * 72.0 / 25.4),
        ("legal", "legal", 612.0, 1008.0),
        ("tabloid", "tabloid", 792.0, 1224.0),
        (" 792 X 612 ", "792x612", 792.0, 612.0),
        ("360.25x504.5", "360.25x504.5", 360.25, 504.5),
    ] {
        let cfg = FmdConfig::parse(&format!("page_size={input}\n")).unwrap();
        assert_eq!(cfg.get_resolved("page_size").as_deref(), Some(normalized));
        let size = cfg.to_theme().page.size;
        assert_eq!(size.width_pt, width as f32);
        assert_eq!(size.height_pt, height as f32);
        assert!(
            cfg.to_json()
                .contains(&format!("\"page_size\":\"{normalized}\""))
        );
        let serialized = cfg.try_to_file_string().unwrap();
        assert_eq!(serialized, format!("page_size={normalized}\n"));
        assert_eq!(FmdConfig::parse(&serialized).unwrap(), cfg);
    }
    assert!(!FmdConfig::default().to_file_string().contains("page_size="));
}

#[test]
fn malformed_page_size_rejects_without_mutating_the_previous_selection() {
    let mut cfg = FmdConfig::parse("page_size=a4").unwrap();
    for value in [
        "custom",
        "a0",
        "",
        "NaNx600",
        "600xinf",
        "0x600",
        "143.999999x600",
        "14400.000001x600",
        "360x504x612",
        "a4\nfont=serif",
    ] {
        let previous = cfg.clone();
        assert!(cfg.set_key_value("page_size", value).is_err(), "{value:?}");
        assert_eq!(cfg, previous);
    }
    let invalid = FmdConfig {
        page_size: Some("a4\nfont=serif".into()),
        ..FmdConfig::default()
    };
    assert!(invalid.try_to_file_string().is_err());
    assert!(!invalid.to_file_string().contains("font=serif"));
}

#[test]
fn page_size_and_margins_resolve_independently_of_config_key_order() {
    let paper_first = FmdConfig::parse("page_size=144x144\nmargin_top_pt=36\nmargin_right_pt=36\nmargin_bottom_pt=36\nmargin_left_pt=36\n").unwrap();
    let paper_last = FmdConfig::parse("margin_left_pt=36\nmargin_bottom_pt=36\nmargin_right_pt=36\nmargin_top_pt=36\npage_size=144x144\n").unwrap();
    assert_eq!(paper_first, paper_last);
    assert_eq!(paper_first.to_theme().page.size.width_pt, 144.0);
    assert_eq!(paper_first.to_theme().page.margins.top_pt, 36.0);
}

#[test]
fn parse_rejects_unknown_key_and_lists_supported_keys() {
    let err = FmdConfig::parse("color=red").expect_err("unknown key is rejected");
    let msg = err.to_string();
    assert!(msg.contains("unknown config key `color`"), "{msg}");
    for &key in CONFIG_KEYS {
        assert!(msg.contains(key), "message should list `{key}`: {msg}");
    }
}

#[test]
fn font_parse_accepts_synonyms_and_rejects_others() {
    assert_eq!(
        FmdConfig::parse("font=sans").unwrap().font,
        Some(FontFamily::Sans)
    );
    assert_eq!(
        FmdConfig::parse("font=serif").unwrap().font,
        Some(FontFamily::Serif)
    );
    assert_eq!(
        FmdConfig::parse("font=sans-serif").unwrap().font,
        Some(FontFamily::Sans)
    );
    let err = FmdConfig::parse("font=comic").expect_err("unsupported font");
    assert_eq!(err.to_string(), "line 1: font must be `sans` or `serif`");
}

#[test]
fn dark_mode_accepts_documented_synonyms_and_rejects_others() {
    for on in ["auto", "on", "true", "AUTO", " On "] {
        let cfg = FmdConfig::parse(&format!("dark_mode={on}")).expect("on-synonym parses");
        assert_eq!(cfg.dark_mode, Some(DarkModePolicy::Auto), "input {on:?}");
    }
    for off in ["disabled", "off", "false", "none", "OFF"] {
        let cfg = FmdConfig::parse(&format!("dark_mode={off}")).expect("off-synonym parses");
        assert_eq!(
            cfg.dark_mode,
            Some(DarkModePolicy::Disabled),
            "input {off:?}"
        );
    }
    let err = FmdConfig::parse("dark_mode=maybe").expect_err("unknown dark_mode");
    assert_eq!(
        err.to_string(),
        "line 1: dark_mode must be `auto` or `disabled`"
    );
}

#[test]
fn set_margins_parse_resolve_and_reject_bad_values() {
    let cfg = FmdConfig::parse(
        "margin_top_pt=54.5\nmargin_right_pt=36\nmargin_bottom_pt=0\nmargin_left_pt=18.25\n",
    )
    .expect("valid margins parse");
    assert!(cfg.margins.is_some());
    // get_resolved formats via json_num (trailing-zero and trailing-dot trimming).
    assert_eq!(cfg.get_resolved("margin_top_pt").as_deref(), Some("54.5"));
    assert_eq!(cfg.get_resolved("margin_right_pt").as_deref(), Some("36"));
    assert_eq!(cfg.get_resolved("margin_bottom_pt").as_deref(), Some("0"));
    assert_eq!(cfg.get_resolved("margin_left_pt").as_deref(), Some("18.25"));

    let nan_err = FmdConfig::parse("margin_top_pt=abc").expect_err("not a number");
    assert_eq!(
        nan_err.to_string(),
        "line 1: margin value must be a number of points"
    );
    let neg_err = FmdConfig::parse("margin_left_pt=-1").expect_err("negative rejected");
    assert_eq!(
        neg_err.to_string(),
        "line 1: margin value must be finite and non-negative"
    );
    let inf_err = FmdConfig::parse("margin_right_pt=inf").expect_err("infinite rejected");
    assert_eq!(
        inf_err.to_string(),
        "line 1: margin value must be finite and non-negative"
    );
}

#[test]
fn to_theme_overlays_font_dark_mode_and_margins() {
    let margins = PageMargins {
        top_pt: 1.0,
        right_pt: 2.0,
        bottom_pt: 3.0,
        left_pt: 4.0,
    };
    let cfg = FmdConfig {
        page_size: None,
        font: Some(FontFamily::Serif),
        appearance: None,
        dark_mode: Some(DarkModePolicy::Disabled),
        theme_colors: Vec::new(),
        custom_css: None,
        margins: Some(margins),
        emoji_strategy: None,
        render: Default::default(),
    };
    let theme = cfg.to_theme();
    assert_eq!(theme.font, FontFamily::Serif);
    assert_eq!(theme.dark_mode, DarkModePolicy::Disabled);
    assert_eq!(theme.page.margins, margins);

    // A default config leaves the theme defaults intact (the None branches).
    let default_theme = FmdConfig::default().to_theme();
    assert_eq!(default_theme.font, FontFamily::Sans);
    assert_eq!(default_theme.dark_mode, DarkModePolicy::Auto);
}

#[test]
fn get_resolved_covers_every_key_and_unknown_returns_none() {
    let cfg = FmdConfig {
        page_size: None,
        font: Some(FontFamily::Serif),
        appearance: None,
        dark_mode: Some(DarkModePolicy::Disabled),
        theme_colors: Vec::new(),
        custom_css: Some(PathBuf::from("/x/y.css")),
        margins: Some(PageMargins {
            top_pt: 10.0,
            right_pt: 20.5,
            bottom_pt: 30.0,
            left_pt: 40.0,
        }),
        emoji_strategy: None,
        render: Default::default(),
    };
    assert_eq!(cfg.get_resolved("font").as_deref(), Some("serif"));
    assert_eq!(cfg.get_resolved("dark_mode").as_deref(), Some("disabled"));
    assert_eq!(cfg.get_resolved("custom_css").as_deref(), Some("/x/y.css"));
    assert_eq!(cfg.get_resolved("page_size").as_deref(), Some("letter"));
    assert_eq!(cfg.get_resolved("margin_top_pt").as_deref(), Some("10"));
    assert_eq!(cfg.get_resolved("margin_right_pt").as_deref(), Some("20.5"));
    assert_eq!(cfg.get_resolved("margin_bottom_pt").as_deref(), Some("30"));
    assert_eq!(cfg.get_resolved("margin_left_pt").as_deref(), Some("40"));
    assert_eq!(
        cfg.get_resolved("emoji_strategy").as_deref(),
        Some("warning"),
        "unset emoji_strategy must resolve, not look like an unknown key"
    );
    for &key in CONFIG_KEYS {
        assert!(
            cfg.get_resolved(key).is_some(),
            "get_resolved({key}) is None; fmd config get would report unknown key"
        );
    }
    // Key normalization: hyphenated/upper-case keys resolve identically.
    assert_eq!(cfg.get_resolved("MARGIN-TOP-PT").as_deref(), Some("10"));
    // Unknown key resolves to None.
    assert_eq!(cfg.get_resolved("nope"), None);
    // An unset custom_css resolves to the empty string, not None.
    assert_eq!(
        FmdConfig::default().get_resolved("custom_css").as_deref(),
        Some("")
    );
}

#[test]
fn to_file_string_serializes_all_fields_and_round_trips() {
    let cfg = FmdConfig {
        page_size: None,
        font: Some(FontFamily::Serif),
        appearance: None,
        dark_mode: Some(DarkModePolicy::Disabled),
        theme_colors: Vec::new(),
        custom_css: Some(PathBuf::from("/themes/custom.css")),
        margins: Some(PageMargins {
            top_pt: 54.5,
            right_pt: 36.0,
            bottom_pt: 54.5,
            left_pt: 36.0,
        }),
        emoji_strategy: None,
        render: Default::default(),
    };
    let serialized = cfg.to_file_string();
    for expected in [
        "font=serif\n",
        "dark_mode=disabled\n",
        "custom_css=/themes/custom.css\n",
        "margin_top_pt=54.5\n",
        "margin_right_pt=36\n",
        "margin_bottom_pt=54.5\n",
        "margin_left_pt=36\n",
    ] {
        assert!(serialized.contains(expected), "missing line {expected:?}");
    }
    assert!(
        !serialized.contains("emoji_strategy="),
        "unset emoji_strategy must stay implicit so v1 files stay byte-stable, got {serialized:?}"
    );
    // Serializing then parsing yields an identical config.
    let reparsed = FmdConfig::parse(&serialized).expect("serialized config must parse");
    assert_eq!(reparsed, cfg);
    // For a representable config, the fallible variant agrees with the infallible one.
    assert_eq!(cfg.try_to_file_string().expect("representable"), serialized);
}

#[test]
fn to_json_escapes_control_and_quote_characters_in_custom_css() {
    let cfg = FmdConfig {
        custom_css: Some(PathBuf::from("q\"b\\c\nd\re\tf\u{0007}g")),
        ..FmdConfig::default()
    };
    let json = cfg.to_json();
    assert!(json.contains("q\\\"b"), "escaped quote: {json}");
    assert!(json.contains("b\\\\c"), "escaped backslash: {json}");
    assert!(json.contains("c\\nd"), "escaped newline: {json}");
    assert!(json.contains("d\\re"), "escaped carriage return: {json}");
    assert!(json.contains("e\\tf"), "escaped tab: {json}");
    assert!(json.contains("f g"), "control char becomes a space: {json}");
    assert!(
        json.contains("\"custom_css\":\"q\\\"b"),
        "custom_css field wrapped in quotes: {json}"
    );
}

#[test]
fn save_to_path_creates_missing_parent_directories_and_writes_file() {
    let base = temp_file("save-nested", "dir");
    let nested = base.join("a").join("b").join("config");
    let cfg = FmdConfig {
        font: Some(FontFamily::Serif),
        ..FmdConfig::default()
    };
    let written = cfg
        .save_to_path(&nested)
        .expect("save must create parents and write");
    assert_eq!(written, nested);
    assert!(nested.exists());
    let contents = fs::read_to_string(&nested).expect("written config is readable");
    assert_eq!(contents, "font=serif\n");
    assert_eq!(FmdConfig::parse(&contents).unwrap(), cfg);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn save_to_path_replaces_existing_config_without_temp_artifacts() {
    let base = temp_file("save-replace", "dir");
    fs::create_dir_all(&base).unwrap();
    let path = base.join("config");
    fs::write(&path, "font=sans\n").unwrap();
    let cfg = FmdConfig {
        font: Some(FontFamily::Serif),
        dark_mode: Some(DarkModePolicy::Disabled),
        ..FmdConfig::default()
    };

    cfg.save_to_path(&path)
        .expect("save must replace an existing config file");

    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "font=serif\ndark_mode=disabled\n"
    );
    assert!(
        fs::read_dir(&base).unwrap().all(|entry| {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            !name.contains(".fmd-tmp") && !name.contains(".fmd-bak")
        }),
        "config save must not leave staged write artifacts"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn save_to_path_rejects_directory_destination_before_staging() {
    let base = temp_file("save-dir-dest", "dir");
    let path = base.join("config");
    fs::create_dir_all(&path).unwrap();
    let cfg = FmdConfig {
        font: Some(FontFamily::Serif),
        ..FmdConfig::default()
    };

    let err = cfg
        .save_to_path(&path)
        .expect_err("a config path that is a directory must fail");

    assert!(matches!(err, ConfigError::Io(_)));
    assert!(path.is_dir(), "failed save must leave the directory intact");
    assert!(
        fs::read_dir(&base).unwrap().all(|entry| {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            !name.contains(".fmd-tmp") && !name.contains(".fmd-bak")
        }),
        "preflight failure must not create staged write artifacts"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn save_to_path_without_parent_writes_into_current_directory() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("fmd-config-bare-{}-{}.conf", std::process::id(), nanos);
    // A bare relative file name has an empty parent component, which the saver
    // filters out, so no directory is created.
    let bare = PathBuf::from(&name);
    let cfg = FmdConfig {
        dark_mode: Some(DarkModePolicy::Disabled),
        ..FmdConfig::default()
    };
    let written_ok = cfg.save_to_path(&bare).is_ok();
    let contents = fs::read_to_string(&bare).ok();
    let _ = fs::remove_file(&bare);
    assert!(
        written_ok,
        "a parent-less relative path must write without creating directories"
    );
    assert_eq!(contents.as_deref(), Some("dark_mode=disabled\n"));
}

// ---------------------------------------------------------------------------
// Env-dependent coverage via real child-process environments (config_path /
// load_default). These cannot be exercised in-process because the crate forbids
// `unsafe`, and edition-2024 `env::set_var` is `unsafe`.
// ---------------------------------------------------------------------------

#[test]
fn config_path_resolves_xdg_config_home_when_no_override() {
    let xdg = temp_file("xdg-root", "d");
    let xdg_s = xdg.display().to_string();
    let out = fmd_env(
        &["config", "path", "--json"],
        &[
            ("FMD_CONFIG", None),
            ("XDG_CONFIG_HOME", Some(xdg_s.as_str())),
            ("APPDATA", None),
        ],
    );
    assert!(out.status.success());
    let expected = json_escaped(&xdg.join("fmd").join("config").display().to_string());
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains(&expected),
        "stdout {stdout} lacks {expected}"
    );
}

#[test]
fn config_path_falls_back_to_home_dot_config_when_xdg_absent() {
    let home = temp_file("home-root", "d");
    let home_s = home.display().to_string();
    let out = fmd_env(
        &["config", "path", "--json"],
        &[
            ("FMD_CONFIG", None),
            ("XDG_CONFIG_HOME", None),
            ("APPDATA", None),
            ("HOME", Some(home_s.as_str())),
        ],
    );
    assert!(out.status.success());
    let expected = json_escaped(
        &home
            .join(".config")
            .join("fmd")
            .join("config")
            .display()
            .to_string(),
    );
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains(&expected),
        "stdout {stdout} lacks {expected}"
    );
}

#[test]
fn config_path_uses_relative_default_when_no_env_is_set() {
    let out = fmd_env(
        &["config", "path", "--json"],
        &[
            ("FMD_CONFIG", None),
            ("XDG_CONFIG_HOME", None),
            ("APPDATA", None),
            ("HOME", None),
        ],
    );
    assert!(out.status.success());
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("\"path\":\"fmd.config\""),
        "stdout: {stdout}"
    );
}

#[test]
fn config_show_reports_config_error_when_path_is_a_directory() {
    let dir = temp_file("dir-config", "d");
    fs::create_dir_all(&dir).unwrap();
    let out = fmd_with_config(&["config", "show", "--json"], &dir);
    assert_eq!(out.status.code(), Some(66));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("\"code\":\"config_error\""),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("reading config"), "stderr: {stderr}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn config_get_unknown_key_reports_usage_error() {
    let config = temp_file("get-unknown", "conf");
    let _ = fs::remove_file(&config);
    let out = fmd_with_config(&["config", "get", "nope", "--json"], &config);
    assert_eq!(out.status.code(), Some(64));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("\"code\":\"usage_error\""),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("unknown config key `nope`"),
        "stderr: {stderr}"
    );
    let _ = fs::remove_file(&config);
}

#[test]
fn config_set_is_rejected_with_no_config_flag() {
    let config = temp_file("no-config-set", "conf");
    let _ = fs::remove_file(&config);
    let out = fmd_with_config(
        &["config", "set", "font", "serif", "--no-config", "--json"],
        &config,
    );
    assert_eq!(out.status.code(), Some(64));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("\"code\":\"usage_error\""),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("cannot be combined with --no-config"),
        "stderr: {stderr}"
    );
    assert!(
        !config.exists(),
        "rejected set must not write a config file"
    );
    let _ = fs::remove_file(&config);
}

#[test]
fn config_set_and_get_margin_round_trips_through_real_file() {
    let config = temp_file("margin", "conf");
    let _ = fs::remove_file(&config);
    let set = fmd_with_config(
        &["config", "set", "margin_top_pt", "54.5", "--json"],
        &config,
    );
    assert!(set.status.success());
    assert!(text(&set.stdout).contains("\"value\":\"54.5\""));
    let on_disk = fs::read_to_string(&config).unwrap();
    assert!(
        on_disk.contains("margin_top_pt=54.5"),
        "config file: {on_disk}"
    );
    let get = fmd_with_config(&["config", "get", "margin_top_pt", "--json"], &config);
    assert!(get.status.success());
    assert!(text(&get.stdout).contains("\"value\":\"54.5\""));
    let _ = fs::remove_file(&config);
}
