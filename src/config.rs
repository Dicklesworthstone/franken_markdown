//! Native `fmd` configuration.
//!
//! This module is compiled only with the CLI feature. The render core and WASM
//! build do not read files, environment variables, or platform paths.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::caret::{CaretStyle, render_caret, span_of_line};
use crate::file_write::{OutputFile, write_outputs_staged};
use crate::span::DiagnosticSeverity;
use crate::{
    DarkModePolicy, FontFamily, PageMargins, SystemAppearance, Theme, ThemeColorScope, ThemeColors,
};

pub(crate) mod page;
pub(crate) mod pdf_spacing;

/// Supported config keys.
pub const CONFIG_KEYS: &[&str] = &[
    "font",
    "appearance",
    "dark_mode",
    "theme_colors",
    "custom_css",
    "page_size",
    "margin_top_pt",
    "margin_right_pt",
    "margin_bottom_pt",
    "margin_left_pt",
    // Forward-compatible policy hook (bead y5i9.2). The default
    // `warning` strategy is honored today; the other two are accepted
    // in input and resolved to `warning` so the policy is machine-
    // readable without changing default behavior. See
    // `docs/EMOJI_FALLBACK.md`.
    "emoji_strategy",
    // Render defaults. A command-line flag wins, then document frontmatter
    // (lang/toc/toc_depth), then these keys.
    "profile",
    "lang",
    "toc",
    "toc_depth",
    "font_scale",
    "html_font_format",
    "font_embedding",
    "microtype",
    "microtype_expansion",
    "pdf_page_numbers",
    "pdf_footnote_backlinks",
    "pdf_split_footnotes",
    "pdf_theme_spacing",
    "pdf_line_height",
    "pdf_table_cell_padding_x_em",
    "pdf_table_cell_padding_y_em",
    "typography_homogeneous",
    "typography_antiriver",
    "typography_pareto",
    "pdf_ragged_right",
    "smart_punctuation",
    "pdf_optimal_pagination",
    "pdf_strict_pagination",
    "pdf_baseline_grid_pt",
];

/// Persistent render defaults from the native config. `None` means the key
/// is unset and the built-in default applies.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RenderDefaults {
    /// Native authoring grammar. `None` preserves the legacy omitted profile.
    pub profile: Option<crate::Profile>,
    pub lang: Option<String>,
    pub toc: Option<bool>,
    pub toc_depth: Option<u8>,
    /// Validated `--font-scale` spelling (preset, percentage or number).
    pub font_scale: Option<String>,
    /// `woff1`, `woff2` or `ttf`.
    pub html_font_format: Option<String>,
    /// `subset` (compact) or `full` (preserve browser/reader shaping tables).
    pub font_embedding: Option<String>,
    /// A `--microtype` mode name (`off`, `protrusion`, `full`, `all`,
    /// `protrusion-only` or `expansion`).
    pub microtype: Option<String>,
    /// Glyph-expansion budget in per mille of the line width (0..=50).
    pub microtype_expansion: Option<u16>,
    pub pdf_page_numbers: Option<bool>,
    /// Link PDF note numbers back to their first citation.
    pub pdf_footnote_backlinks: Option<bool>,
    /// Continue long text PDF notes across page feet.
    pub pdf_split_footnotes: Option<bool>,
    /// Apply shared theme body leading and per-side table-cell padding to PDF.
    pub pdf_theme_spacing: Option<bool>,
    /// Validated body/table leading multiplier, retained at input precision.
    pub pdf_line_height: Option<String>,
    /// Validated per-side horizontal table padding in em.
    pub pdf_table_cell_padding_x_em: Option<String>,
    /// Validated per-side vertical table padding in em.
    pub pdf_table_cell_padding_y_em: Option<String>,
    pub typography_homogeneous: Option<bool>,
    pub typography_antiriver: Option<bool>,
    /// Set PDF body paragraphs flush left (ragged right) instead of justified.
    pub pdf_ragged_right: Option<bool>,
    /// Curly quotes, en/em dashes and ellipses in every output format.
    pub smart_punctuation: Option<bool>,
    pub typography_pareto: Option<bool>,
    pub pdf_optimal_pagination: Option<bool>,
    /// Require exact page-boundary planning; refuse a weaker fallback.
    pub pdf_strict_pagination: Option<bool>,
    /// Validated baseline-grid spacing in points, or `0` to disable the grid.
    pub pdf_baseline_grid_pt: Option<String>,
}

impl RenderDefaults {
    pub(crate) fn pdf_theme_spacing_enabled(&self) -> bool {
        self.pdf_theme_spacing.unwrap_or(
            self.pdf_line_height.is_some()
                || self.pdf_table_cell_padding_x_em.is_some()
                || self.pdf_table_cell_padding_y_em.is_some(),
        )
    }

    fn flag_mut(&mut self, key: &str) -> Option<&mut Option<bool>> {
        Some(match key {
            "toc" => &mut self.toc,
            "pdf_page_numbers" => &mut self.pdf_page_numbers,
            "pdf_footnote_backlinks" => &mut self.pdf_footnote_backlinks,
            "pdf_split_footnotes" => &mut self.pdf_split_footnotes,
            "pdf_theme_spacing" => &mut self.pdf_theme_spacing,
            "typography_homogeneous" => &mut self.typography_homogeneous,
            "typography_antiriver" => &mut self.typography_antiriver,
            "pdf_ragged_right" => &mut self.pdf_ragged_right,
            "smart_punctuation" => &mut self.smart_punctuation,
            "typography_pareto" => &mut self.typography_pareto,
            "pdf_optimal_pagination" => &mut self.pdf_optimal_pagination,
            "pdf_strict_pagination" => &mut self.pdf_strict_pagination,
            _ => return None,
        })
    }

    /// `(key, value)` for every set key, in `CONFIG_KEYS` order.
    fn entries(&self) -> Vec<(&'static str, String)> {
        let flag = |value: Option<bool>| value.map(|on| on.to_string());
        [
            (
                "profile",
                self.profile.map(|profile| profile.as_str().to_string()),
            ),
            ("lang", self.lang.clone()),
            ("toc", flag(self.toc)),
            ("toc_depth", self.toc_depth.map(|depth| depth.to_string())),
            ("font_scale", self.font_scale.clone()),
            ("html_font_format", self.html_font_format.clone()),
            ("font_embedding", self.font_embedding.clone()),
            ("microtype", self.microtype.clone()),
            (
                "microtype_expansion",
                self.microtype_expansion.map(|budget| budget.to_string()),
            ),
            ("pdf_page_numbers", flag(self.pdf_page_numbers)),
            ("pdf_footnote_backlinks", flag(self.pdf_footnote_backlinks)),
            ("pdf_split_footnotes", flag(self.pdf_split_footnotes)),
            ("pdf_theme_spacing", flag(self.pdf_theme_spacing)),
            ("pdf_line_height", self.pdf_line_height.clone()),
            (
                "pdf_table_cell_padding_x_em",
                self.pdf_table_cell_padding_x_em.clone(),
            ),
            (
                "pdf_table_cell_padding_y_em",
                self.pdf_table_cell_padding_y_em.clone(),
            ),
            ("typography_homogeneous", flag(self.typography_homogeneous)),
            ("typography_antiriver", flag(self.typography_antiriver)),
            ("pdf_ragged_right", flag(self.pdf_ragged_right)),
            ("smart_punctuation", flag(self.smart_punctuation)),
            ("typography_pareto", flag(self.typography_pareto)),
            ("pdf_optimal_pagination", flag(self.pdf_optimal_pagination)),
            ("pdf_strict_pagination", flag(self.pdf_strict_pagination)),
            ("pdf_baseline_grid_pt", self.pdf_baseline_grid_pt.clone()),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)))
        .collect()
    }

    fn set(&mut self, key: &str, value: &str) -> Option<std::result::Result<(), String>> {
        let value = value.trim();
        if let Some(slot) = self.flag_mut(key) {
            return Some(
                parse_flag(value)
                    .map(|on| *slot = Some(on))
                    .ok_or_else(|| format!("{key} must be `true` or `false`")),
            );
        }
        let choice = |allowed: &[&str]| {
            let lower = value.to_ascii_lowercase();
            if allowed.contains(&lower.as_str()) {
                Ok(Some(lower))
            } else {
                Err(format!("{key} must be one of: {}", allowed.join(", ")))
            }
        };
        let result = match key {
            "profile" => match value.to_ascii_lowercase().as_str() {
                "commonmark-gfm" => {
                    self.profile = Some(crate::Profile::CommonMarkGfm);
                    Ok(())
                }
                "gfm-plus" => {
                    self.profile = Some(crate::Profile::GfmPlus);
                    Ok(())
                }
                _ => Err("profile must be `commonmark-gfm` or `gfm-plus`".to_string()),
            },
            "lang" => {
                if value.is_empty()
                    || value.len() > 35
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    Err("lang must be a language tag like `en`, `de` or `pt-BR`".to_string())
                } else {
                    self.lang = Some(value.to_string());
                    Ok(())
                }
            }
            "toc_depth" => match value.parse::<u8>() {
                Ok(depth @ 1..=6) => {
                    self.toc_depth = Some(depth);
                    Ok(())
                }
                _ => Err("toc_depth must be a heading level from 1 to 6".to_string()),
            },
            "font_scale" => {
                if crate::FontScale::parse(value).is_some() {
                    self.font_scale = Some(value.to_string());
                    Ok(())
                } else {
                    Err("font_scale must be xs, sm, md, lg, xl, 2xl, a percentage like `125%` or a number like `1.2`".to_string())
                }
            }
            "html_font_format" => {
                choice(&["woff1", "woff2", "ttf"]).map(|v| self.html_font_format = v)
            }
            "font_embedding" => choice(&["subset", "full"]).map(|v| self.font_embedding = v),
            "microtype" => {
                choice(&crate::layout::MicrotypeOptions::MODE_NAMES).map(|v| self.microtype = v)
            }
            "microtype_expansion" => match value.parse::<u16>() {
                Ok(budget)
                    if budget <= crate::layout::MicrotypeOptions::MAX_EXPANSION_PER_MILLE =>
                {
                    self.microtype_expansion = Some(budget);
                    Ok(())
                }
                _ => Err("microtype_expansion must be a per-mille budget from 0 to 50".to_string()),
            },
            "pdf_line_height" | "pdf_table_cell_padding_x_em" | "pdf_table_cell_padding_y_em" => {
                pdf_spacing::parse_value(key, value).map(|number| {
                    let slot = match key {
                        "pdf_line_height" => &mut self.pdf_line_height,
                        "pdf_table_cell_padding_x_em" => &mut self.pdf_table_cell_padding_x_em,
                        _ => &mut self.pdf_table_cell_padding_y_em,
                    };
                    *slot = Some(number.to_string());
                })
            }
            "pdf_baseline_grid_pt" => page::parse_baseline_grid(value)
                .map(|grid| {
                    self.pdf_baseline_grid_pt =
                        Some(grid.map_or_else(
                            || "0".to_string(),
                            |grid| grid.spacing_points().to_string(),
                        ));
                })
                .map_err(|error| error.to_string()),
            _ => return None,
        };
        Some(result)
    }

    fn resolved(&self, key: &str) -> Option<String> {
        if key == "pdf_theme_spacing" {
            return Some(self.pdf_theme_spacing_enabled().to_string());
        }
        if let Some(value) = self.entries().into_iter().find(|(k, _)| *k == key) {
            return Some(value.1);
        }
        let spacing = crate::ThemeSpacing::default();
        match key {
            "pdf_line_height" => return Some(spacing.line_height.to_string()),
            "pdf_table_cell_padding_x_em" => {
                return Some(spacing.table_cell_padding_x_em.to_string());
            }
            "pdf_table_cell_padding_y_em" => {
                return Some(spacing.table_cell_padding_y_em.to_string());
            }
            _ => {}
        }
        Some(
            match key {
                "profile" => "legacy",
                "lang" => "",
                "toc_depth" => "3",
                "font_scale" => "md",
                "html_font_format" => "woff1",
                "font_embedding" => "subset",
                "microtype" => "off",
                // Unset follows the mode: 15 for modes that expand, else 0.
                "microtype_expansion" => "",
                "pdf_baseline_grid_pt" => "0",
                "toc"
                | "pdf_page_numbers"
                | "pdf_footnote_backlinks"
                | "pdf_split_footnotes"
                | "typography_homogeneous"
                | "typography_antiriver"
                | "pdf_ragged_right"
                | "smart_punctuation"
                | "typography_pareto"
                | "pdf_optimal_pagination"
                | "pdf_strict_pagination" => "false",
                _ => return None,
            }
            .to_string(),
        )
    }

    fn to_json(&self) -> String {
        let mut fields: Vec<String> = self
            .entries()
            .into_iter()
            .map(|(key, value)| {
                let is_raw = value == "true"
                    || value == "false"
                    || matches!(
                        key,
                        "toc_depth"
                            | "microtype_expansion"
                            | "pdf_baseline_grid_pt"
                            | "pdf_line_height"
                            | "pdf_table_cell_padding_x_em"
                            | "pdf_table_cell_padding_y_em"
                    );
                if is_raw {
                    format!("\"{key}\":{value}")
                } else {
                    format!("\"{key}\":\"{}\"", json_escape(&value))
                }
            })
            .collect();
        if self.profile.is_none() {
            // Omission has legacy analysis semantics as well as the extended
            // source grammar. Do not report it as an explicit dialect choice.
            fields.insert(0, "\"profile\":null".to_string());
        }
        format!("{{{}}}", fields.join(","))
    }
}

fn parse_flag(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Some(true),
        "false" | "off" | "no" | "0" => Some(false),
        _ => None,
    }
}

/// Native CLI configuration. Every field is optional; unresolved values come
/// from the built-in [`Theme`] default so renders stay deterministic.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FmdConfig {
    pub font: Option<FontFamily>,
    /// Shared publication palette. Omission retains automatic appearance.
    pub appearance: Option<SystemAppearance>,
    pub dark_mode: Option<DarkModePolicy>,
    /// Shared `ThemeColors` token overrides in canonical `[scope:]token=#hex`
    /// form. CLI `--theme-color` flags layer on top of these defaults.
    pub theme_colors: Vec<String>,
    pub custom_css: Option<PathBuf>,
    /// Validated paper name or `WIDTHxHEIGHT` in points. Keep the dimensions
    /// for custom paper so saving another key cannot lose the selected size.
    pub page_size: Option<String>,
    pub margins: Option<PageMargins>,
    /// Resolved emoji + symbol fallback strategy (bead y5i9.2). `None`
    /// means "use the v1 default", which the renderer treats as
    /// `EmojiStrategy::Warning`. Stored as the resolved enum (not a raw
    /// string) so the JSON / `config show` output is normalized and a
    /// future `noto_subset` or `drawn` strategy just adds a new variant.
    pub emoji_strategy: Option<EmojiStrategy>,
    /// Render defaults (`lang`, `toc`, `font_scale`, `microtype`, ...).
    pub render: RenderDefaults,
}

/// Config read/parse/write error.
#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Parse(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::Parse(msg) => f.write_str(msg),
        }
    }
}

impl ConfigError {
    /// Caret block for a parse error against the config source.
    ///
    /// [`Display`] stays the short `line N: …` message so `--json` envelopes
    /// that interpolate `{e}` remain byte-identical. Human paths call this.
    #[must_use]
    pub fn render_caret(
        &self,
        source: &str,
        file: Option<&str>,
        style: CaretStyle,
    ) -> Option<String> {
        let ConfigError::Parse(msg) = self else {
            return None;
        };
        let line_no = parse_line_number(msg)?;
        let span = span_of_line(source, line_no);
        Some(render_caret(
            source,
            span,
            file,
            msg,
            DiagnosticSeverity::Error,
            style,
        ))
    }
}

#[inline(always)]
fn parse_line_number(msg: &str) -> Option<usize> {
    let rest = msg.strip_prefix("line ")?;
    let digits = rest.split(':').next()?.trim();
    let n: usize = digits.parse().ok()?;
    (n >= 1).then_some(n)
}

impl From<std::io::Error> for ConfigError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

pub type ConfigResult<T> = std::result::Result<T, ConfigError>;

impl FmdConfig {
    /// Load the default native config path. Missing config means defaults.
    pub fn load_default() -> ConfigResult<Self> {
        let path = config_path();
        match std::fs::read_to_string(&path) {
            Ok(src) => Self::parse(&src),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(ConfigError::Io(err)),
        }
    }

    /// Save to the default native config path.
    pub fn save_default(&self) -> ConfigResult<PathBuf> {
        self.save_to_path(config_path())
    }

    /// Save to an explicit native config path.
    ///
    /// The config file format is line-oriented (`key=value`). Values that
    /// contain line breaks cannot be represented safely, so this method rejects
    /// them rather than writing a file that could inject additional keys.
    pub fn save_to_path(&self, path: impl AsRef<Path>) -> ConfigResult<PathBuf> {
        let path = path.as_ref();
        let serialized = self.try_to_file_string()?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        write_outputs_staged(&[OutputFile {
            path,
            bytes: serialized.as_bytes(),
        }])
        .map_err(|err| ConfigError::Io(err.source))?;
        Ok(path.to_path_buf())
    }

    /// Parse `key=value` config text, plus optional `[theme.colors]` sections
    /// (`[theme.colors]`, `[theme.colors.light]`, `[theme.colors.dark]`,
    /// `[theme.colors.both]`).
    pub fn parse(src: &str) -> ConfigResult<Self> {
        let mut cfg = Self::default();
        let mut color_section: Option<ThemeColorScope> = None;
        for (idx, raw) in src.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(section_name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                color_section = match section_name.trim().to_ascii_lowercase().as_str() {
                    "theme" => None,
                    "theme.colors" => Some(ThemeColorScope::Active),
                    "theme.colors.light" => Some(ThemeColorScope::Light),
                    "theme.colors.dark" => Some(ThemeColorScope::Dark),
                    "theme.colors.both" => Some(ThemeColorScope::Both),
                    other => {
                        return Err(ConfigError::Parse(format!(
                            "line {}: unknown config section [{other}]; supported sections: [theme], [theme.colors], [theme.colors.light], [theme.colors.dark], [theme.colors.both]",
                            idx + 1
                        )));
                    }
                };
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err(ConfigError::Parse(format!(
                    "line {}: expected key=value",
                    idx + 1
                )));
            };
            let key = key.trim();
            let value = unquote(value.trim());
            if let Some(scope) = color_section {
                let spec = scope.format_spec(key, value);
                let (parsed_scope, token, hex) = Theme::parse_color_override(&spec)
                    .map_err(|err| ConfigError::Parse(format!("line {}: {err}", idx + 1)))?;
                cfg.upsert_theme_color(parsed_scope, token, hex);
            } else {
                cfg.set_key_value(key, value)
                    .map_err(|msg| ConfigError::Parse(format!("line {}: {msg}", idx + 1)))?;
            }
        }
        Ok(cfg)
    }

    /// Set one supported key.
    pub fn set_key_value(&mut self, key: &str, value: &str) -> std::result::Result<(), String> {
        let normalized = normalize_key(key);
        if let Some(result) = self.render.set(&normalized, value) {
            return result;
        }
        if let Some(rest) = normalized.strip_prefix("theme_color.") {
            if contains_line_break(value) {
                return Err(
                    "theme_color value must be a single line; remove newline characters"
                        .to_string(),
                );
            }
            let (scope, token) = parse_theme_color_key(rest)?;
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                self.remove_theme_color(scope, token);
            } else {
                let hex = ThemeColors::parse_hex_color(trimmed).map_err(|err| err.to_string())?;
                self.upsert_theme_color(scope, token, hex);
            }
            return Ok(());
        }
        match normalized.as_str() {
            "font" => {
                self.font = Some(
                    FontFamily::parse(value)
                        .ok_or_else(|| "font must be `sans` or `serif`".to_string())?,
                );
            }
            "appearance" => {
                self.appearance = Some(value.parse().map_err(str::to_string)?);
            }
            "dark_mode" => {
                self.dark_mode = Some(parse_dark_mode(value)?);
            }
            "theme_colors" => {
                if contains_line_break(value) {
                    return Err(
                        "theme_colors must be a single line; remove newline characters".to_string(),
                    );
                }
                let trimmed = value.trim();
                if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                    self.theme_colors.clear();
                } else {
                    let mut parsed = Vec::new();
                    for raw_entry in trimmed.split(',') {
                        let entry = raw_entry.trim();
                        if entry.is_empty() {
                            return Err(
                                "theme_colors contains an empty entry; use comma-separated [light:|dark:|both:]TOKEN=#HEX overrides"
                                    .to_string(),
                            );
                        }
                        parsed.push(
                            Theme::parse_color_override(entry).map_err(|err| err.to_string())?,
                        );
                    }
                    self.theme_colors.clear();
                    for (scope, token, hex) in parsed {
                        self.upsert_theme_color(scope, token, hex);
                    }
                }
            }
            "custom_css" => {
                if contains_line_break(value) {
                    return Err(
                        "custom_css path must be a single line; remove newline characters"
                            .to_string(),
                    );
                }
                let trimmed = value.trim();
                self.custom_css = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(PathBuf::from(trimmed))
                };
            }
            "page_size" => {
                self.page_size = Some(page::parse_size(value)?.config_value());
            }
            "margin_top_pt" => self.set_margin(|m, v| m.top_pt = v, value)?,
            "margin_right_pt" => self.set_margin(|m, v| m.right_pt = v, value)?,
            "margin_bottom_pt" => self.set_margin(|m, v| m.bottom_pt = v, value)?,
            "margin_left_pt" => self.set_margin(|m, v| m.left_pt = v, value)?,
            "emoji_strategy" => {
                // Accepted values: warning, noto_subset, drawn (and common
                // synonyms). All three are stored; only `Warning` is
                // currently acted on by the renderer. See
                // `docs/EMOJI_FALLBACK.md` for the policy.
                self.emoji_strategy = Some(parse_emoji_strategy(value)?);
            }
            _ => {
                return Err(format!(
                    "unknown config key `{key}`; supported keys: {}",
                    CONFIG_KEYS.join(", ")
                ));
            }
        }
        Ok(())
    }

    /// Resolve a key to the effective value used by rendering.
    #[must_use]
    pub fn get_resolved(&self, key: &str) -> Option<String> {
        let theme = self.to_theme();
        let normalized = normalize_key(key);
        if let Some(rest) = normalized.strip_prefix("theme_color.") {
            let (scope, token) = parse_theme_color_key(rest).ok()?;
            let palette = match scope {
                ThemeColorScope::Active | ThemeColorScope::Both => {
                    theme.effective_colors(false, false)
                }
                ThemeColorScope::Light => &theme.colors,
                ThemeColorScope::Dark => &theme.dark_colors,
            };
            return palette.get_token(token).map(str::to_string);
        }
        match normalized.as_str() {
            "font" => Some(theme.font.as_str().to_string()),
            "appearance" => Some(theme.appearance.as_str().to_string()),
            "dark_mode" => Some(theme.dark_mode.as_str().to_string()),
            "theme_colors" => Some(self.theme_colors.join(",")),
            "custom_css" => Some(
                self.custom_css
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
            ),
            "page_size" => Some(self.resolved_page_size()),
            "margin_top_pt" => Some(json_num(theme.page.margins.top_pt)),
            "margin_right_pt" => Some(json_num(theme.page.margins.right_pt)),
            "margin_bottom_pt" => Some(json_num(theme.page.margins.bottom_pt)),
            "margin_left_pt" => Some(json_num(theme.page.margins.left_pt)),
            // Unset is the v1 default: renderer and CLI both treat it as warning.
            "emoji_strategy" => Some(self.emoji_strategy.unwrap_or_default().as_str().to_string()),
            other => self.render.resolved(other),
        }
    }

    /// Resolve this config into a full theme.
    #[must_use]
    pub fn to_theme(&self) -> Theme {
        self.to_theme_with_appearance(None)
    }

    /// Resolve an explicit command-line appearance before applying configured
    /// typography and paper, so choosing a palette never resets those values.
    pub(crate) fn to_theme_with_appearance(&self, appearance: Option<SystemAppearance>) -> Theme {
        let mut theme = Theme::for_appearance(appearance.or(self.appearance).unwrap_or_default());
        if let Some(font) = self.font {
            theme = theme.with_font(font);
        }
        if let Some(dark_mode) = self.dark_mode {
            theme = theme.with_dark_mode(dark_mode);
        }
        if let Some(selected) = &self.page_size
            && let Ok(paper) = page::parse_size(selected)
        {
            theme.page.size = paper.size();
        }
        if let Some(margins) = self.margins {
            theme.page.margins = margins;
        }
        if !self.theme_colors.is_empty() {
            let _ = theme.apply_color_overrides(&self.theme_colors);
        }
        theme
    }

    /// Stable JSON object for CLI surfaces.
    #[must_use]
    pub fn to_json(&self) -> String {
        let theme = self.to_theme();
        let custom_css = self
            .custom_css
            .as_ref()
            .map(|p| format!("\"{}\"", json_escape(&p.display().to_string())))
            .unwrap_or_else(|| "null".to_string());
        let theme_colors = self
            .theme_colors
            .iter()
            .map(|spec| format!("\"{}\"", json_escape(spec)))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"font\":\"{}\",\"appearance\":\"{}\",\"dark_mode\":\"{}\",\"theme_colors\":[{}],\"custom_css\":{},\"page_size\":\"{}\",\
             \"margins\":{{\"top_pt\":{},\"right_pt\":{},\"bottom_pt\":{},\"left_pt\":{}}},\
             \"emoji_strategy\":\"{}\",\"render\":{}}}",
            theme.font.as_str(),
            theme.appearance.as_str(),
            theme.dark_mode.as_str(),
            theme_colors,
            custom_css,
            self.resolved_page_size(),
            json_num(theme.page.margins.top_pt),
            json_num(theme.page.margins.right_pt),
            json_num(theme.page.margins.bottom_pt),
            json_num(theme.page.margins.left_pt),
            self.emoji_strategy.unwrap_or_default().as_str(),
            self.render.to_json(),
        )
    }

    /// Deterministic file representation.
    #[must_use]
    pub fn to_file_string(&self) -> String {
        self.to_file_string_inner(false).unwrap_or_default()
    }

    /// Deterministic file representation, rejecting values that cannot be
    /// safely represented in the current line-oriented format.
    pub fn try_to_file_string(&self) -> ConfigResult<String> {
        self.to_file_string_inner(true)
    }

    fn to_file_string_inner(&self, reject_invalid: bool) -> ConfigResult<String> {
        let mut out = String::new();
        if let Some(font) = self.font {
            out.push_str("font=");
            out.push_str(font.as_str());
            out.push('\n');
        }
        if let Some(appearance) = self.appearance {
            out.push_str("appearance=");
            out.push_str(appearance.as_str());
            out.push('\n');
        }
        if let Some(dark_mode) = self.dark_mode {
            out.push_str("dark_mode=");
            out.push_str(dark_mode.as_str());
            out.push('\n');
        }
        if !self.theme_colors.is_empty() {
            let mut normalized_entries = Vec::with_capacity(self.theme_colors.len());
            for entry in &self.theme_colors {
                match Theme::parse_color_override(entry) {
                    Ok((scope, token, hex)) => {
                        normalized_entries.push(scope.format_spec(token, &hex));
                    }
                    Err(err) if reject_invalid => return Err(ConfigError::Parse(err.to_string())),
                    Err(_) => {}
                }
            }
            if !normalized_entries.is_empty() {
                out.push_str("theme_colors=");
                out.push_str(&normalized_entries.join(","));
                out.push('\n');
            }
        }
        if let Some(path) = &self.custom_css {
            let path = path.display().to_string();
            if contains_line_break(&path) {
                if reject_invalid {
                    return Err(ConfigError::Parse(
                        "custom_css path must be a single line; remove newline characters"
                            .to_string(),
                    ));
                }
            } else {
                out.push_str("custom_css=");
                out.push_str(&path);
                out.push('\n');
            }
        }
        if let Some(selected) = &self.page_size {
            match page::parse_size(selected) {
                Ok(paper) => {
                    out.push_str("page_size=");
                    out.push_str(&paper.config_value());
                    out.push('\n');
                }
                Err(message) if reject_invalid => return Err(ConfigError::Parse(message)),
                Err(_) => {}
            }
        }
        if let Some(margins) = self.margins {
            out.push_str("margin_top_pt=");
            out.push_str(&json_num(margins.top_pt));
            out.push('\n');
            out.push_str("margin_right_pt=");
            out.push_str(&json_num(margins.right_pt));
            out.push('\n');
            out.push_str("margin_bottom_pt=");
            out.push_str(&json_num(margins.bottom_pt));
            out.push('\n');
            out.push_str("margin_left_pt=");
            out.push_str(&json_num(margins.left_pt));
            out.push('\n');
        }
        if let Some(strategy) = self.emoji_strategy {
            out.push_str("emoji_strategy=");
            out.push_str(strategy.as_str());
            out.push('\n');
        }
        for (key, value) in self.render.entries() {
            out.push_str(key);
            out.push('=');
            out.push_str(&value);
            out.push('\n');
        }
        Ok(out)
    }

    fn resolved_page_size(&self) -> String {
        self.page_size
            .as_deref()
            .and_then(|selected| page::parse_size(selected).ok())
            .map(|paper| paper.config_value())
            .unwrap_or_else(|| "letter".to_string())
    }

    fn set_margin(
        &mut self,
        update: impl FnOnce(&mut PageMargins, f32),
        value: &str,
    ) -> std::result::Result<(), String> {
        let parsed = value
            .trim()
            .parse::<f32>()
            .map_err(|_| "margin value must be a number of points".to_string())?;
        if !parsed.is_finite() || parsed < 0.0 {
            return Err("margin value must be finite and non-negative".to_string());
        }
        let mut margins = self.margins.unwrap_or_default();
        update(&mut margins, parsed);
        self.margins = Some(margins);
        Ok(())
    }

    fn upsert_theme_color(&mut self, scope: ThemeColorScope, token: &'static str, hex: String) {
        self.remove_theme_color(scope, token);
        self.theme_colors.push(scope.format_spec(token, &hex));
    }

    fn remove_theme_color(&mut self, scope: ThemeColorScope, token: &'static str) {
        self.theme_colors.retain(|existing| {
            Theme::parse_color_override(existing)
                .map(|(s, t, _)| !(s == scope && t == token))
                .unwrap_or(true)
        });
    }
}

fn parse_theme_color_key(
    rest: &str,
) -> std::result::Result<(ThemeColorScope, &'static str), String> {
    let (scope, raw_token) = if let Some((prefix, token)) = rest.split_once('.') {
        let scope = match prefix {
            "light" => ThemeColorScope::Light,
            "dark" => ThemeColorScope::Dark,
            "both" => ThemeColorScope::Both,
            other => {
                return Err(format!(
                    "unknown theme_color scope `{other}`; expected `theme_color.<token>`, `theme_color.light.<token>`, `theme_color.dark.<token>`, or `theme_color.both.<token>`"
                ));
            }
        };
        (scope, token)
    } else {
        (ThemeColorScope::Active, rest)
    };
    let canonical = ThemeColors::canonical_token_name(raw_token).ok_or_else(|| {
        format!(
            "unknown theme color token `{raw_token}`; valid tokens (snake_case or kebab-case): {}",
            ThemeColors::TOKEN_NAMES.join(", ")
        )
    })?;
    Ok((scope, canonical))
}

/// Default config path using explicit override, XDG, platform env, then HOME.
#[must_use]
pub fn config_path() -> PathBuf {
    if let Some(path) = non_empty_env("FMD_CONFIG") {
        return PathBuf::from(path);
    }
    if let Some(path) = non_empty_env("XDG_CONFIG_HOME") {
        return Path::new(&path).join("fmd").join("config");
    }
    if cfg!(windows)
        && let Some(path) = non_empty_env("APPDATA")
    {
        return Path::new(&path).join("fmd").join("config");
    }
    if let Some(home) = non_empty_env("HOME") {
        return Path::new(&home).join(".config").join("fmd").join("config");
    }
    PathBuf::from("fmd.config")
}

fn parse_dark_mode(value: &str) -> std::result::Result<DarkModePolicy, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "auto" | "on" | "true" => Ok(DarkModePolicy::Auto),
        "disabled" | "off" | "false" | "none" => Ok(DarkModePolicy::Disabled),
        _ => Err("dark_mode must be `auto` or `disabled`".to_string()),
    }
}

/// Emoji + symbol fallback policy (bead y5i9.2). See `docs/EMOJI_FALLBACK.md`
/// for the full ADR; in short, only `Warning` is honored today and the
/// other variants are reserved forward-compatibly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EmojiStrategy {
    /// Render `.notdef` and emit a `missing_glyphs` warning. The v1
    /// default and the only strategy honored today.
    #[default]
    Warning,
    /// Reserved for a future curated Noto Sans Symbols / Noto Emoji
    /// subset. Accepted on input so the policy is machine-readable;
    /// resolves to `Warning` until the bundled face lands.
    NotoSubset,
    /// Reserved for a future per-glyph vector-drawing path (fmd-math's
    /// `drawn.rs` precedent). Resolves to `Warning` until a benchmark
    /// proves the hot-path cost is acceptable.
    Drawn,
}

impl EmojiStrategy {
    /// Stable machine selector for robot/JSON output. The strings are
    /// the values the CLI accepts in `key=value` form.
    #[inline(always)]
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::NotoSubset => "noto_subset",
            Self::Drawn => "drawn",
        }
    }
}

fn parse_emoji_strategy(value: &str) -> std::result::Result<EmojiStrategy, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "warning" | "warn" => Ok(EmojiStrategy::Warning),
        "noto" | "noto_subset" | "noto-emoji" | "noto-emoji-subset" => {
            Ok(EmojiStrategy::NotoSubset)
        }
        "drawn" | "draw" | "vector" => Ok(EmojiStrategy::Drawn),
        _ => Err("emoji_strategy must be one of `warning`, `noto_subset`, or `drawn`".to_string()),
    }
}
fn normalize_key(key: &str) -> String {
    key.trim().replace('-', "_").to_ascii_lowercase()
}

#[inline(always)]
fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value)
}

#[inline(always)]
fn contains_line_break(value: &str) -> bool {
    value.chars().any(|ch| matches!(ch, '\n' | '\r'))
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|value| !value.is_empty())
}

fn json_num(value: f32) -> String {
    // Non-finite values serialize to invalid JSON tokens (`NaN`/`inf`); fold to
    // `0` so `fmd config show --json` output always parses (mirrors css_num and
    // theme::json_num). CLI-set margins are already finite-guarded on input.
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
mod tests {
    use super::{CONFIG_KEYS, ConfigError, EmojiStrategy, FmdConfig, json_num};
    use crate::caret::CaretStyle;

    #[test]
    fn json_num_folds_non_finite_to_zero() {
        // `fmd config show --json` must always parse; a non-finite margin would
        // otherwise emit the invalid tokens `NaN`/`inf`.
        assert_eq!(json_num(f32::NAN), "0");
        assert_eq!(json_num(f32::INFINITY), "0");
        assert_eq!(json_num(f32::NEG_INFINITY), "0");
        assert_eq!(json_num(72.0), "72");
        assert_eq!(json_num(0.5), "0.5");
    }

    #[test]
    fn parse_error_caret_follows_str_lines_not_lone_cr() {
        // `str::lines` (and therefore `FmdConfig::parse`) does not treat a lone
        // CR as a record separator. The caret must not invent a second line, or
        // `line 1:` would highlight `font=sans` while the invalid value is the
        // mashed remainder.
        let src = "font=sans\rdark_mode=bogus";
        let err = FmdConfig::parse(src).unwrap_err();
        match &err {
            ConfigError::Parse(msg) => assert!(
                msg.starts_with("line 1:"),
                "lone CR is one parse line, got {msg}"
            ),
            other => panic!("expected parse error, got {other:?}"),
        }
        let caret = err
            .render_caret(src, Some("fmd.toml"), CaretStyle::default())
            .expect("parse errors produce a caret");
        assert!(
            caret.contains("fmd.toml:1:"),
            "caret must stay on parse line 1, got {caret:?}"
        );
        assert!(
            !caret.contains("fmd.toml:2:"),
            "lone CR must not invent line 2, got {caret:?}"
        );

        let crlf = "font=sans\r\ndark_mode=bogus";
        let err = FmdConfig::parse(crlf).unwrap_err();
        match &err {
            ConfigError::Parse(msg) => assert!(
                msg.starts_with("line 2:"),
                "CRLF is two parse lines, got {msg}"
            ),
            other => panic!("expected parse error, got {other:?}"),
        }
        let caret = err
            .render_caret(crlf, Some("fmd.toml"), CaretStyle::default())
            .expect("parse errors produce a caret");
        assert!(
            caret.contains("fmd.toml:2:"),
            "CRLF caret must follow parse line 2, got {caret:?}"
        );
        assert!(
            caret.contains("dark_mode=bogus"),
            "gutter should show the bad key=value, got {caret:?}"
        );
    }

    #[test]
    fn emoji_strategy_parses_all_documented_values() {
        // bead y5i9.2: `emoji_strategy` is the forward-compat policy hook.
        // All three documented values must parse; an unknown value must
        // fail loudly (no silent default).
        let cases = [
            ("warning", EmojiStrategy::Warning),
            ("warn", EmojiStrategy::Warning),
            ("noto_subset", EmojiStrategy::NotoSubset),
            ("noto-emoji", EmojiStrategy::NotoSubset),
            ("drawn", EmojiStrategy::Drawn),
            ("vector", EmojiStrategy::Drawn),
        ];
        for (raw, expected) in cases {
            let cfg = FmdConfig::parse(&format!("emoji_strategy={raw}")).expect(raw);
            assert_eq!(
                cfg.emoji_strategy,
                Some(expected),
                "{raw} must resolve to {expected:?}"
            );
            assert_eq!(cfg.emoji_strategy.unwrap().as_str(), expected.as_str());
        }
    }

    #[test]
    fn emoji_strategy_default_is_none_so_renderer_uses_warning() {
        // The config is Optional. When unset, the renderer falls back to
        // `EmojiStrategy::Warning` (the v1 default), preserving the
        // existing behavior so a missing config does not change output.
        let cfg = FmdConfig::default();
        assert!(
            cfg.emoji_strategy.is_none(),
            "default config must not pin emoji_strategy (v1 default = warning)"
        );
        // as_str() round-trips so a future JSON / robot envelope can
        // surface the effective strategy.
        assert_eq!(EmojiStrategy::default().as_str(), "warning");
        assert_eq!(EmojiStrategy::Warning.as_str(), "warning");
        assert_eq!(EmojiStrategy::NotoSubset.as_str(), "noto_subset");
        assert_eq!(EmojiStrategy::Drawn.as_str(), "drawn");
    }

    #[test]
    fn emoji_strategy_rejects_unknown_values_loudly() {
        // The "no silent behavior change" rule means a typo must NOT
        // resolve to a fallback. The error names the valid values so an
        // agent or human can fix it in one round trip.
        let err = FmdConfig::parse("emoji_strategy=bogus").unwrap_err();
        let ConfigError::Parse(msg) = &err else {
            panic!("expected ConfigError::Parse, got {err:?}");
        };
        assert!(
            msg.contains("emoji_strategy"),
            "error names the key, got {msg}"
        );
        assert!(msg.contains("warning"), "error lists `warning`, got {msg}");
        assert!(
            msg.contains("noto_subset"),
            "error lists `noto_subset`, got {msg}"
        );
        assert!(msg.contains("drawn"), "error lists `drawn`, got {msg}");
    }

    #[test]
    fn emoji_strategy_is_in_config_keys_registry() {
        // The robot/docs contract: `fmd config show` and the
        // `unknown config key` error both surface every supported key.
        // Adding the field to the struct without the registry entry would
        // be a regression on the discoverability contract.
        assert!(
            CONFIG_KEYS.contains(&"emoji_strategy"),
            "emoji_strategy must be in CONFIG_KEYS for fmd config show and the unknown-key error"
        );
    }

    #[test]
    fn every_config_key_resolves_and_emoji_strategy_round_trips() {
        // `fmd config get` treats None as "unknown key". Every CONFIG_KEYS
        // entry must therefore resolve, including the default (unset) case.
        let default = FmdConfig::default();
        for &key in CONFIG_KEYS {
            assert!(
                default.get_resolved(key).is_some(),
                "get_resolved({key}) must not look like an unknown key"
            );
        }
        assert_eq!(
            default.get_resolved("emoji_strategy").as_deref(),
            Some("warning"),
            "unset emoji_strategy resolves to the v1 default"
        );

        let mut cfg = FmdConfig::default();
        cfg.set_key_value("emoji_strategy", "drawn")
            .expect("drawn is a documented value");
        assert_eq!(cfg.emoji_strategy, Some(EmojiStrategy::Drawn));
        assert_eq!(cfg.get_resolved("emoji_strategy").as_deref(), Some("drawn"));
        let serialized = cfg.try_to_file_string().expect("representable");
        assert!(
            serialized.contains("emoji_strategy=drawn\n"),
            "set values must persist, got {serialized:?}"
        );
        let reparsed = FmdConfig::parse(&serialized).expect("serialized config must parse");
        assert_eq!(reparsed.emoji_strategy, Some(EmojiStrategy::Drawn));
        assert!(
            cfg.to_json().contains("\"emoji_strategy\":\"drawn\""),
            "JSON show/get envelopes must name the resolved strategy, got {}",
            cfg.to_json()
        );
        assert!(
            default.to_json().contains("\"emoji_strategy\":\"warning\""),
            "JSON default must name the v1 strategy, got {}",
            default.to_json()
        );
    }

    #[test]
    fn strict_pagination_defaults_off_and_round_trips_boolean_policy() {
        let mut config = FmdConfig::default();
        assert!(CONFIG_KEYS.contains(&"pdf_strict_pagination"));
        assert_eq!(config.render.pdf_strict_pagination, None);
        assert_eq!(
            config.get_resolved("pdf_strict_pagination").as_deref(),
            Some("false")
        );
        for (value, expected) in [("true", true), ("false", false)] {
            config
                .set_key_value("pdf_strict_pagination", value)
                .unwrap();
            assert_eq!(config.render.pdf_strict_pagination, Some(expected));
            let serialized = config.try_to_file_string().unwrap();
            assert!(serialized.contains(&format!("pdf_strict_pagination={value}\n")));
            assert_eq!(FmdConfig::parse(&serialized).unwrap(), config);
            assert!(
                config
                    .to_json()
                    .contains(&format!("\"pdf_strict_pagination\":{value}"))
            );
        }
        let previous = config.clone();
        let error = config
            .set_key_value("pdf_strict_pagination", "sometimes")
            .unwrap_err();
        assert!(error.to_string().contains("must be `true` or `false`"));
        assert_eq!(config, previous);
    }

    #[test]
    fn theme_colors_config_key_sections_and_layering_round_trip() {
        assert!(CONFIG_KEYS.contains(&"theme_colors"));
        let mut cfg = FmdConfig::default();
        assert_eq!(cfg.get_resolved("theme_colors").as_deref(), Some(""));

        cfg.set_key_value(
            "theme_colors",
            "accent=#7C3AED, code-bg=#EEF2FF, dark:bg=#10141C",
        )
        .unwrap();
        assert_eq!(
            cfg.get_resolved("theme_colors").as_deref(),
            Some("accent=#7c3aed,code_bg=#eef2ff,dark:bg=#10141c")
        );
        assert_eq!(
            cfg.get_resolved("theme_color.accent").as_deref(),
            Some("#7c3aed")
        );
        assert_eq!(
            cfg.get_resolved("theme_color.dark.bg").as_deref(),
            Some("#10141c")
        );

        let serialized = cfg.try_to_file_string().unwrap();
        assert!(
            serialized.contains("theme_colors=accent=#7c3aed,code_bg=#eef2ff,dark:bg=#10141c\n")
        );
        let reparsed = FmdConfig::parse(&serialized).unwrap();
        assert_eq!(reparsed, cfg);
        assert!(cfg.to_json().contains(
            "\"theme_colors\":[\"accent=#7c3aed\",\"code_bg=#eef2ff\",\"dark:bg=#10141c\"]"
        ));

        // `[theme.colors]` and scoped section syntax parse to the same model.
        let sectioned = FmdConfig::parse(
            "font=serif\n\
             [theme.colors]\n\
             accent = \"#7c3aed\"\n\
             code-bg = #eef2ff\n\
             [theme.colors.dark]\n\
             bg = #10141c\n",
        )
        .unwrap();
        assert_eq!(sectioned.theme_colors, cfg.theme_colors);
        assert_eq!(sectioned.to_theme().colors.accent, "#7c3aed");
        assert_eq!(sectioned.to_theme().colors.code_bg, "#eef2ff");
        assert_eq!(sectioned.to_theme().dark_colors.bg, "#10141c");

        // Clearing via `none` removes configured overrides.
        cfg.set_key_value("theme_colors", "none").unwrap();
        assert!(cfg.theme_colors.is_empty());

        // Invalid override is rejected without mutating config.
        let before = sectioned.clone();
        let err = FmdConfig::parse("[theme.colors]\naccent = #12345678\n").unwrap_err();
        assert!(err.to_string().contains("#RRGGBB"));
        assert_eq!(sectioned, before);
    }
}
