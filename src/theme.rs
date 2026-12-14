//! Shared theme/style model for HTML, PDF, CLI JSON, and WASM callers.
//!
//! The model is deliberately typed and dependency-free. It is "serializable
//! enough" through stable hand-rolled JSON snippets without pulling in `serde`
//! or a config stack, and it keeps visual decisions in one place so HTML and
//! PDF can converge on the same typography, colour, spacing, and page contract.

pub(crate) mod page_geometry;

/// The default body font family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontFamily {
    /// A clean, highly-readable sans-serif (the default).
    #[default]
    Sans,
    /// A beautiful serif for long-form reading.
    Serif,
}

impl FontFamily {
    /// Parse a CLI/config string (`sans`/`serif`).
    #[inline]
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("sans")
            || trimmed.eq_ignore_ascii_case("sans-serif")
            || trimmed.eq_ignore_ascii_case("sansserif")
        {
            Some(Self::Sans)
        } else if trimmed.eq_ignore_ascii_case("serif") {
            Some(Self::Serif)
        } else {
            None
        }
    }

    /// Stable config/JSON spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sans => "sans",
            Self::Serif => "serif",
        }
    }
}

/// Monospace font family used for inline and fenced code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MonoFontFamily {
    /// High-quality documentation-code stack.
    #[default]
    Documentation,
}

impl MonoFontFamily {
    /// Stable config/JSON spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Documentation => "documentation",
        }
    }
}

/// Dark-mode CSS policy for all-in-one HTML output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DarkModePolicy {
    /// Emit a `prefers-color-scheme: dark` override.
    #[default]
    Auto,
    /// Emit only the light/default palette.
    Disabled,
}

impl DarkModePolicy {
    /// Stable config/JSON spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Disabled => "disabled",
        }
    }
}

/// Code token palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CodeTheme {
    /// GitHub/Cursor-like light tokens with dark-mode counterparts.
    #[default]
    GitHub,
}

impl CodeTheme {
    /// Stable config/JSON spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
        }
    }

    pub(crate) const fn colors(self, dark: bool) -> CodeColors<'static> {
        match (self, dark) {
            (Self::GitHub, false) => CodeColors {
                keyword: "#cf222e",
                type_name: "#953800",
                function: "#6639ba",
                string: "#0a3069",
                number: "#0550ae",
                comment: "#6e7781",
            },
            (Self::GitHub, true) => CodeColors {
                keyword: "#ff7b72",
                type_name: "#ffa657",
                function: "#d2a8ff",
                string: "#a5d6ff",
                number: "#79c0ff",
                comment: "#8b949e",
            },
        }
    }
}

/// One token palette shared by the HTML, PDF and EPUB emitters. High-contrast
/// appearances borrow the actual foreground instead of adding low-contrast hue.
#[derive(Clone, Copy)]
pub(crate) struct CodeColors<'a> {
    pub keyword: &'a str,
    pub type_name: &'a str,
    pub function: &'a str,
    pub string: &'a str,
    pub number: &'a str,
    pub comment: &'a str,
}

fn dark_hex_background(color: &str) -> Option<bool> {
    let hex = color.trim().strip_prefix('#')?;
    let component = |start: usize, end: usize| u32::from_str_radix(hex.get(start..end)?, 16).ok();
    let (r, g, b) = match hex.len() {
        3 => (
            component(0, 1)? * 17,
            component(1, 2)? * 17,
            component(2, 3)? * 17,
        ),
        6 => (component(0, 2)?, component(2, 4)?, component(4, 6)?),
        _ => return None,
    };
    Some(r * 299 + g * 587 + b * 114 < 128_000)
}

/// Host and user appearance preferences for rendering (Plan §5.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SystemAppearance {
    /// Follow host system appearance (light, dark, or high-contrast).
    #[default]
    Auto,
    /// Light appearance with light background and crisp dark text.
    Light,
    /// Standard dark appearance with dark background.
    Dark,
    /// Reference-inspired charcoal dark appearance (§5.7).
    Charcoal,
    /// High-contrast light appearance with pure white background and maximum contrast.
    HighContrastLight,
    /// High-contrast dark appearance with pure black background and maximum contrast.
    HighContrastDark,
}

impl SystemAppearance {
    /// Stable config/JSON spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Charcoal => "charcoal",
            Self::HighContrastLight => "high-contrast-light",
            Self::HighContrastDark => "high-contrast-dark",
        }
    }

    /// Whether this appearance is high-contrast.
    #[must_use]
    pub const fn is_high_contrast(self) -> bool {
        matches!(self, Self::HighContrastLight | Self::HighContrastDark)
    }

    /// Whether this appearance is a dark variant.
    #[must_use]
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark | Self::Charcoal | Self::HighContrastDark)
    }
}

impl std::str::FromStr for SystemAppearance {
    type Err = &'static str;

    /// Parse a canonical appearance name used by configuration and native tools.
    /// The accepted names are the stable spellings returned by [`Self::as_str`].
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "auto" => Ok(Self::Auto),
            "light" => Ok(Self::Light),
            "dark" => Ok(Self::Dark),
            "charcoal" => Ok(Self::Charcoal),
            "high-contrast-light" => Ok(Self::HighContrastLight),
            "high-contrast-dark" => Ok(Self::HighContrastDark),
            _ => Err(
                "appearance must be auto, light, dark, charcoal, high-contrast-light, or high-contrast-dark",
            ),
        }
    }
}

/// Code ligature policy for source code views and code fences (Plan §13.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CodeLigatures {
    /// Conservative ligatures (arrows ->, =>, !=, <=, >=; never obscure distinct source characters).
    #[default]
    Conservative,
    /// All code ligatures disabled.
    Off,
    /// All available OpenType code ligatures enabled.
    All,
}

impl CodeLigatures {
    /// Stable config/JSON spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Conservative => "conservative",
            Self::Off => "off",
            Self::All => "all",
        }
    }

    /// Whether arrows and standard operator ligatures are enabled.
    #[must_use]
    pub const fn allows_arrows(self) -> bool {
        matches!(self, Self::Conservative | Self::All)
    }

    /// Whether character-obscuring ligatures (e.g. triple equals, underscores) are forbidden.
    #[must_use]
    pub const fn preserves_character_boundaries(self) -> bool {
        matches!(self, Self::Conservative | Self::Off)
    }
}

/// Colour tokens shared by HTML and the PDF style layer.
///
/// Plan §5.7: "Directory borders, language color accents, selection, search matches,
/// and diagnostics must have distinct visual roles. Never rely solely on hue."
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeColors {
    pub fg: String,
    pub fg_muted: String,
    pub bg: String,
    pub bg_subtle: String,
    pub border: String,
    pub border_muted: String,
    pub code_bg: String,
    pub stripe: String,
    pub quote_fg: String,
    pub quote_bar: String,
    pub accent: String,
    /// Visual selection highlight background (Plan §5.7).
    pub selection_bg: String,
    /// Visual selection highlight text colour.
    pub selection_fg: String,
    /// Search match highlight background.
    pub search_match_bg: String,
    /// Search match highlight text colour.
    pub search_match_fg: String,
    /// Directory borders with distinct visual role (not relying solely on hue).
    pub directory_border: String,
    /// Diagnostic error colour.
    pub diagnostic_error: String,
    /// Diagnostic warning colour.
    pub diagnostic_warning: String,
    /// Diagnostic info colour.
    pub diagnostic_info: String,
}

impl ThemeColors {
    /// Light Cursor/GitHub-like palette.
    #[must_use]
    pub fn light() -> Self {
        Self {
            fg: "#1f2328".to_string(),
            fg_muted: "#59636e".to_string(),
            bg: "#ffffff".to_string(),
            bg_subtle: "#f6f8fa".to_string(),
            border: "#d1d9e0".to_string(),
            border_muted: "#e6e8eb".to_string(),
            code_bg: "#f6f8fa".to_string(),
            stripe: "#f6f8fa".to_string(),
            quote_fg: "#59636e".to_string(),
            quote_bar: "#d1d9e0".to_string(),
            accent: "#0969da".to_string(),
            selection_bg: "#b6d7ff".to_string(),
            selection_fg: "#000000".to_string(),
            search_match_bg: "#fff59d".to_string(),
            search_match_fg: "#24292f".to_string(),
            directory_border: "#54a0ff".to_string(),
            diagnostic_error: "#cf222e".to_string(),
            diagnostic_warning: "#9a6700".to_string(),
            diagnostic_info: "#0969da".to_string(),
        }
    }

    /// Dark palette paired with [`Self::light`].
    #[must_use]
    pub fn dark() -> Self {
        Self {
            fg: "#e6edf3".to_string(),
            fg_muted: "#9198a1".to_string(),
            bg: "#0d1117".to_string(),
            bg_subtle: "#161b22".to_string(),
            border: "#2f3742".to_string(),
            border_muted: "#21262d".to_string(),
            code_bg: "#161b22".to_string(),
            stripe: "#12171e".to_string(),
            quote_fg: "#9198a1".to_string(),
            quote_bar: "#2f3742".to_string(),
            accent: "#4493f8".to_string(),
            selection_bg: "#264f78".to_string(),
            selection_fg: "#ffffff".to_string(),
            search_match_bg: "#5a4b15".to_string(),
            search_match_fg: "#ffffff".to_string(),
            directory_border: "#388bfd".to_string(),
            diagnostic_error: "#f85149".to_string(),
            diagnostic_warning: "#d29922".to_string(),
            diagnostic_info: "#58a6ff".to_string(),
        }
    }

    /// Reference-inspired charcoal theme (Plan §5.7).
    #[must_use]
    pub fn charcoal() -> Self {
        Self {
            fg: "#e6edf3".to_string(),
            fg_muted: "#9da7b3".to_string(),
            bg: "#1a1d21".to_string(),
            bg_subtle: "#22262b".to_string(),
            border: "#323842".to_string(),
            border_muted: "#282c34".to_string(),
            code_bg: "#22262b".to_string(),
            stripe: "#1e2227".to_string(),
            quote_fg: "#9da7b3".to_string(),
            quote_bar: "#3e4451".to_string(),
            accent: "#61afef".to_string(),
            selection_bg: "#3e4451".to_string(),
            selection_fg: "#ffffff".to_string(),
            search_match_bg: "#e5c07b".to_string(),
            search_match_fg: "#1e2227".to_string(),
            directory_border: "#4b5263".to_string(),
            diagnostic_error: "#e06c75".to_string(),
            diagnostic_warning: "#e5c07b".to_string(),
            diagnostic_info: "#61afef".to_string(),
        }
    }

    /// High-contrast light theme with maximum readability (Plan §5.7).
    #[must_use]
    pub fn high_contrast_light() -> Self {
        Self {
            fg: "#000000".to_string(),
            fg_muted: "#111111".to_string(),
            bg: "#ffffff".to_string(),
            bg_subtle: "#f0f0f0".to_string(),
            border: "#000000".to_string(),
            border_muted: "#333333".to_string(),
            code_bg: "#f0f0f0".to_string(),
            stripe: "#e8e8e8".to_string(),
            quote_fg: "#111111".to_string(),
            quote_bar: "#000000".to_string(),
            accent: "#0000ee".to_string(),
            selection_bg: "#000080".to_string(),
            selection_fg: "#ffffff".to_string(),
            search_match_bg: "#ffff00".to_string(),
            search_match_fg: "#000000".to_string(),
            directory_border: "#000000".to_string(),
            diagnostic_error: "#cc0000".to_string(),
            diagnostic_warning: "#885500".to_string(),
            diagnostic_info: "#0000ee".to_string(),
        }
    }

    /// High-contrast dark theme with maximum readability (Plan §5.7).
    #[must_use]
    pub fn high_contrast_dark() -> Self {
        Self {
            fg: "#ffffff".to_string(),
            fg_muted: "#eeeeee".to_string(),
            bg: "#000000".to_string(),
            bg_subtle: "#121212".to_string(),
            border: "#ffffff".to_string(),
            border_muted: "#cccccc".to_string(),
            code_bg: "#121212".to_string(),
            stripe: "#1c1c1c".to_string(),
            quote_fg: "#eeeeee".to_string(),
            quote_bar: "#ffffff".to_string(),
            accent: "#66b2ff".to_string(),
            selection_bg: "#ffffff".to_string(),
            selection_fg: "#000000".to_string(),
            search_match_bg: "#ffff00".to_string(),
            search_match_fg: "#000000".to_string(),
            directory_border: "#ffffff".to_string(),
            diagnostic_error: "#ff6666".to_string(),
            diagnostic_warning: "#ffcc00".to_string(),
            diagnostic_info: "#66b2ff".to_string(),
        }
    }

    /// All supported `ThemeColors` token names in canonical `snake_case`.
    ///
    /// Both `snake_case` and `kebab-case` spellings (case-insensitive ASCII)
    /// are accepted by [`Self::canonical_token_name`], [`Self::set_token`],
    /// [`Self::get_token`], and [`Theme::apply_color_override`].
    pub const TOKEN_NAMES: &'static [&'static str] = &[
        "fg",
        "fg_muted",
        "bg",
        "bg_subtle",
        "border",
        "border_muted",
        "code_bg",
        "stripe",
        "quote_fg",
        "quote_bar",
        "accent",
        "selection_bg",
        "selection_fg",
        "search_match_bg",
        "search_match_fg",
        "directory_border",
        "diagnostic_error",
        "diagnostic_warning",
        "diagnostic_info",
    ];

    /// Resolve a `snake_case` or `kebab-case` token name (case-insensitive
    /// ASCII) to its canonical `snake_case` name in [`Self::TOKEN_NAMES`].
    #[must_use]
    pub fn canonical_token_name(token: &str) -> Option<&'static str> {
        let trimmed = token.trim();
        let bytes = trimmed.as_bytes();
        if bytes.is_empty() || bytes.len() > 32 {
            return None;
        }
        let mut buf = [0u8; 32];
        for (slot, &b) in buf.iter_mut().zip(bytes.iter()) {
            *slot = match b {
                b'-' => b'_',
                b'A'..=b'Z' => b + 32,
                b'a'..=b'z' | b'_' => b,
                _ => return None,
            };
        }
        let normalized = std::str::from_utf8(&buf[..bytes.len()]).ok()?;
        match normalized {
            "fg" => Some("fg"),
            "fg_muted" => Some("fg_muted"),
            "bg" => Some("bg"),
            "bg_subtle" => Some("bg_subtle"),
            "border" => Some("border"),
            "border_muted" => Some("border_muted"),
            "code_bg" => Some("code_bg"),
            "stripe" => Some("stripe"),
            "quote_fg" => Some("quote_fg"),
            "quote_bar" => Some("quote_bar"),
            "accent" => Some("accent"),
            "selection_bg" => Some("selection_bg"),
            "selection_fg" => Some("selection_fg"),
            "search_match_bg" => Some("search_match_bg"),
            "search_match_fg" => Some("search_match_fg"),
            "directory_border" => Some("directory_border"),
            "diagnostic_error" => Some("diagnostic_error"),
            "diagnostic_warning" => Some("diagnostic_warning"),
            "diagnostic_info" => Some("diagnostic_info"),
            _ => None,
        }
    }

    /// Validate and normalize an opaque ASCII hex color (`#RGB` or `#RRGGBB`).
    ///
    /// Alpha hex spellings (`#RGBA`, `#RRGGBBAA`), missing leading `#`, and
    /// non-hex values are rejected so HTML, PDF, EPUB, and SVG share one
    /// unambiguous RGB color contract.
    ///
    /// # Errors
    /// Returns [`crate::RenderError::InvalidInput`] if `value` is not a valid
    /// opaque 3-digit or 6-digit ASCII hex color with a leading `#`.
    pub fn parse_hex_color(value: &str) -> crate::Result<String> {
        let trimmed = value.trim();
        let Some(hex) = trimmed.strip_prefix('#') else {
            return Err(crate::RenderError::InvalidInput(format!(
                "invalid theme color value {value:?}; expected opaque #RGB or #RRGGBB ASCII hex with a leading `#` (e.g. #7c3aed or #09f)"
            )));
        };
        if !matches!(hex.len(), 3 | 6) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(crate::RenderError::InvalidInput(format!(
                "invalid theme color value {value:?}; expected opaque #RGB or #RRGGBB ASCII hex (3 or 6 hex digits; alpha formats like #RGBA/#RRGGBBAA are not supported)"
            )));
        }
        Ok(trimmed.to_ascii_lowercase())
    }

    /// Read a color token by `snake_case` or `kebab-case` name.
    #[must_use]
    pub fn get_token(&self, token: &str) -> Option<&str> {
        let canonical = Self::canonical_token_name(token)?;
        Some(match canonical {
            "fg" => &self.fg,
            "fg_muted" => &self.fg_muted,
            "bg" => &self.bg,
            "bg_subtle" => &self.bg_subtle,
            "border" => &self.border,
            "border_muted" => &self.border_muted,
            "code_bg" => &self.code_bg,
            "stripe" => &self.stripe,
            "quote_fg" => &self.quote_fg,
            "quote_bar" => &self.quote_bar,
            "accent" => &self.accent,
            "selection_bg" => &self.selection_bg,
            "selection_fg" => &self.selection_fg,
            "search_match_bg" => &self.search_match_bg,
            "search_match_fg" => &self.search_match_fg,
            "directory_border" => &self.directory_border,
            "diagnostic_error" => &self.diagnostic_error,
            "diagnostic_warning" => &self.diagnostic_warning,
            "diagnostic_info" => &self.diagnostic_info,
            _ => return None,
        })
    }

    /// Set a single color token by `snake_case` or `kebab-case` name using a
    /// validated opaque `#RGB` or `#RRGGBB` hex color.
    ///
    /// Both the token name and color value are validated before mutating
    /// `self`.
    ///
    /// # Errors
    /// Returns [`crate::RenderError::InvalidInput`] on an unknown token name
    /// or malformed color string.
    pub fn set_token(&mut self, token: &str, value: &str) -> crate::Result<()> {
        let canonical = Self::canonical_token_name(token).ok_or_else(|| {
            crate::RenderError::InvalidInput(format!(
                "unknown theme color token {token:?}; valid tokens (snake_case or kebab-case): {}",
                Self::TOKEN_NAMES.join(", ")
            ))
        })?;
        let normalized = Self::parse_hex_color(value)?;
        self.set_canonical_token(canonical, normalized);
        Ok(())
    }

    fn set_canonical_token(&mut self, canonical: &'static str, value: String) {
        match canonical {
            "fg" => self.fg = value,
            "fg_muted" => self.fg_muted = value,
            "bg" => self.bg = value,
            "bg_subtle" => self.bg_subtle = value,
            "border" => self.border = value,
            "border_muted" => self.border_muted = value,
            "code_bg" => self.code_bg = value,
            "stripe" => self.stripe = value,
            "quote_fg" => self.quote_fg = value,
            "quote_bar" => self.quote_bar = value,
            "accent" => self.accent = value,
            "selection_bg" => self.selection_bg = value,
            "selection_fg" => self.selection_fg = value,
            "search_match_bg" => self.search_match_bg = value,
            "search_match_fg" => self.search_match_fg = value,
            "directory_border" => self.directory_border = value,
            "diagnostic_error" => self.diagnostic_error = value,
            "diagnostic_warning" => self.diagnostic_warning = value,
            "diagnostic_info" => self.diagnostic_info = value,
            _ => {}
        }
    }
}

/// Target palette for a [`Theme`] color token override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ThemeColorScope {
    /// Target the theme's active static palette: `dark_colors` for
    /// [`SystemAppearance::Dark`] and [`SystemAppearance::HighContrastDark`],
    /// and `colors` for [`SystemAppearance::Auto`], [`SystemAppearance::Light`],
    /// [`SystemAppearance::Charcoal`], and
    /// [`SystemAppearance::HighContrastLight`].
    ///
    /// Under [`SystemAppearance::Auto`], targeting `colors` keeps HTML `:root`,
    /// EPUB base CSS, PDF, and SVG aligned while leaving
    /// `@media (prefers-color-scheme: dark)` (`dark_colors`) readable unless
    /// overridden explicitly with [`Self::Dark`] (`dark:`) or [`Self::Both`]
    /// (`both:`).
    #[default]
    Active,
    /// Target the base/light palette (`Theme::colors`).
    Light,
    /// Target the dark palette (`Theme::dark_colors`).
    Dark,
    /// Target both `Theme::colors` and `Theme::dark_colors`.
    Both,
}

impl ThemeColorScope {
    /// Canonical prefix spelling for non-default scopes.
    #[must_use]
    pub const fn prefix(self) -> Option<&'static str> {
        match self {
            Self::Active => None,
            Self::Light => Some("light"),
            Self::Dark => Some("dark"),
            Self::Both => Some("both"),
        }
    }

    /// Format a validated override in canonical `[SCOPE:]TOKEN=#HEX` form.
    #[must_use]
    pub fn format_spec(self, token: &str, hex: &str) -> String {
        match self.prefix() {
            Some(prefix) => format!("{prefix}:{token}={hex}"),
            None => format!("{token}={hex}"),
        }
    }
}

impl Default for ThemeColors {
    fn default() -> Self {
        Self::light()
    }
}

/// Spacing and density tokens shared across renderers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeSpacing {
    /// Base font size in CSS px; PDF treats this as the visual baseline token.
    pub base_px: u16,
    /// Readable content measure in CSS px.
    pub max_width_px: u16,
    /// Body line-height/leading multiplier.
    pub line_height: f32,
    /// Default corner radius in px for tables/code/images.
    pub radius_px: u16,
    /// Table cell vertical padding in em.
    pub table_cell_padding_y_em: f32,
    /// Table cell horizontal padding in em.
    pub table_cell_padding_x_em: f32,
}

impl Default for ThemeSpacing {
    fn default() -> Self {
        Self {
            base_px: 16,
            max_width_px: 760,
            line_height: 1.7,
            radius_px: 8,
            table_cell_padding_y_em: 0.55,
            table_cell_padding_x_em: 0.85,
        }
    }
}

impl ThemeSpacing {
    /// Return a copy with base font size and readable measure scaled by a typographic scale.
    #[must_use]
    pub fn with_font_scale(mut self, scale: FontScale) -> Self {
        let factor = scale.scale_factor();
        self.base_px = scale.html_base_px().round() as u16;
        self.max_width_px = ((760.0 * factor).round() as u16).max(400);
        self
    }
}

/// PDF/page size in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSize {
    /// Stable name for CLI/config/WASM surfaces.
    pub name: &'static str,
    pub width_pt: f32,
    pub height_pt: f32,
}

impl PageSize {
    /// US Letter.
    pub const LETTER: Self = Self {
        name: "letter",
        width_pt: 612.0,
        height_pt: 792.0,
    };
}

impl Default for PageSize {
    fn default() -> Self {
        Self::LETTER
    }
}

/// Page margins in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageMargins {
    pub top_pt: f32,
    pub right_pt: f32,
    pub bottom_pt: f32,
    pub left_pt: f32,
}

impl Default for PageMargins {
    fn default() -> Self {
        Self {
            top_pt: 72.0,
            right_pt: 72.0,
            bottom_pt: 72.0,
            left_pt: 72.0,
        }
    }
}

/// An opt-in PDF body baseline grid, stored in integer milli-points.
///
/// The grid starts at the top content edge of each page. Body text, including
/// headings, code, tables, lists, quotes and page notes, advances to this grid.
/// Running headers/footers and glyphs inside figures retain their own geometry.
/// A grid cannot be combined with a positive `PdfOptions::fit_to_pages` target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaselineGrid {
    spacing_milli_points: u32,
}

impl BaselineGrid {
    /// Admit a finite pitch from 1 through 144 points, rounded once to the
    /// nearest milli-point. Disable the grid with `PageStyle::baseline_grid =
    /// None`; zero is not an enabled pitch.
    ///
    /// # Errors
    /// Returns `RenderError::InvalidInput` with a `pdf_baseline_grid:` prefix
    /// for a non-finite or out-of-range value, before renderer-precision casts.
    pub fn from_points(spacing: f64) -> crate::Result<Self> {
        if !spacing.is_finite() || !(1.0..=144.0).contains(&spacing) {
            return Err(crate::RenderError::InvalidInput(
                "pdf_baseline_grid: spacing must be a finite value from 1 through 144 points"
                    .to_string(),
            ));
        }
        Ok(Self {
            spacing_milli_points: (spacing * 1000.0).round() as u32,
        })
    }

    /// Admitted pitch in points, after milli-point quantization.
    #[must_use]
    pub fn spacing_points(self) -> f64 {
        f64::from(self.spacing_milli_points) / 1000.0
    }

    /// Exact pitch used by the PDF pager, in milli-points.
    #[must_use]
    pub const fn spacing_milli_points(self) -> u32 {
        self.spacing_milli_points
    }
}

/// Page style contract for PDF and future paged WASM/native renderers.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PageStyle {
    pub size: PageSize,
    pub margins: PageMargins,
    /// Optional body baseline grid. `None` preserves ordinary layout bytes.
    pub baseline_grid: Option<BaselineGrid>,
}

/// A render theme.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    /// Body font family.
    pub font: FontFamily,
    /// Monospace font family.
    pub mono_font: MonoFontFamily,
    /// Light/default colour palette.
    pub colors: ThemeColors,
    /// Dark colour palette used when [`Self::dark_mode`] is [`DarkModePolicy::Auto`].
    pub dark_colors: ThemeColors,
    /// Spacing, measure, leading, radius, and table-density tokens.
    pub spacing: ThemeSpacing,
    /// Page contract used by PDF and future paged renderers.
    pub page: PageStyle,
    /// Code token palette.
    pub code_theme: CodeTheme,
    /// Dark-mode CSS policy.
    pub dark_mode: DarkModePolicy,
    /// Host/user appearance preference (Plan §5.7).
    pub appearance: SystemAppearance,
    /// Code ligature policy for source code views and code fences (Plan §13.8).
    pub code_ligatures: CodeLigatures,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            font: FontFamily::Sans,
            mono_font: MonoFontFamily::Documentation,
            colors: ThemeColors::light(),
            dark_colors: ThemeColors::dark(),
            spacing: ThemeSpacing::default(),
            page: PageStyle::default(),
            code_theme: CodeTheme::GitHub,
            dark_mode: DarkModePolicy::Auto,
            appearance: SystemAppearance::Auto,
            code_ligatures: CodeLigatures::Conservative,
        }
    }
}

impl Theme {
    /// A fixed document appearance must not be overridden by host media state.
    pub(crate) fn automatic_dark_mode(&self) -> bool {
        self.appearance == SystemAppearance::Auto && self.dark_mode == DarkModePolicy::Auto
    }

    pub(crate) fn code_colors<'a>(&self, colors: &'a ThemeColors) -> CodeColors<'a> {
        if self.appearance.is_high_contrast() {
            let foreground = colors.fg.as_str();
            CodeColors {
                keyword: foreground,
                type_name: foreground,
                function: foreground,
                string: foreground,
                number: foreground,
                comment: foreground,
            }
        } else {
            let dark = dark_hex_background(&colors.code_bg)
                .or_else(|| dark_hex_background(&colors.bg))
                .unwrap_or_else(|| self.appearance.is_dark());
            self.code_theme.colors(dark)
        }
    }

    /// Resolve one shared syntax token against an effective document palette.
    ///
    /// Custom renderers can pass the result of [`Self::effective_colors`] to
    /// use the same light, dark and high-contrast choices as HTML and PDF.
    /// Plain text and punctuation retain the foreground; operators use the
    /// numeric token color. No host appearance or environment is consulted.
    #[must_use]
    pub fn code_color<'a>(&self, colors: &'a ThemeColors, token: crate::highlight::Tok) -> &'a str {
        use crate::highlight::Tok;
        let syntax = self.code_colors(colors);
        match token {
            Tok::Plain | Tok::Punct => &colors.fg,
            Tok::Keyword => syntax.keyword,
            Tok::Type => syntax.type_name,
            Tok::Func => syntax.function,
            Tok::Str => syntax.string,
            Tok::Number | Tok::Operator => syntax.number,
            Tok::Comment => syntax.comment,
        }
    }

    /// The default sans theme.
    #[must_use]
    pub fn sans() -> Self {
        Self::default()
    }

    /// A serif variant of the default theme.
    #[must_use]
    pub fn serif() -> Self {
        Self::default().with_font(FontFamily::Serif)
    }

    /// Construct the built-in theme for an appearance, including its palettes.
    ///
    /// Apply font, page and spacing customizations after selecting this preset.
    /// Use [`Self::with_appearance`] to change only the appearance preference
    /// while retaining a theme's custom palettes. [`SystemAppearance::Auto`]
    /// preserves the default theme and its output unchanged.
    #[must_use]
    pub fn for_appearance(appearance: SystemAppearance) -> Self {
        match appearance {
            SystemAppearance::Auto => Self::default(),
            SystemAppearance::Light | SystemAppearance::Dark => {
                Self::default().with_appearance(appearance)
            }
            SystemAppearance::Charcoal => Self::charcoal(),
            SystemAppearance::HighContrastLight => Self::high_contrast_light(),
            SystemAppearance::HighContrastDark => Self::high_contrast_dark(),
        }
    }

    /// Reference-inspired charcoal dark theme (Plan §5.7).
    #[must_use]
    pub fn charcoal() -> Self {
        Self {
            colors: ThemeColors::charcoal(),
            dark_colors: ThemeColors::charcoal(),
            appearance: SystemAppearance::Charcoal,
            ..Self::default()
        }
    }

    /// High-contrast light theme with maximum readability (Plan §5.7).
    #[must_use]
    pub fn high_contrast_light() -> Self {
        Self {
            colors: ThemeColors::high_contrast_light(),
            dark_colors: ThemeColors::high_contrast_dark(),
            appearance: SystemAppearance::HighContrastLight,
            ..Self::default()
        }
    }

    /// High-contrast dark theme with maximum readability (Plan §5.7).
    #[must_use]
    pub fn high_contrast_dark() -> Self {
        Self {
            colors: ThemeColors::high_contrast_dark(),
            dark_colors: ThemeColors::high_contrast_dark(),
            appearance: SystemAppearance::HighContrastDark,
            ..Self::default()
        }
    }

    /// Return a copy with a different body font family.
    #[must_use]
    pub fn with_font(mut self, font: FontFamily) -> Self {
        self.font = font;
        self
    }

    /// Return a copy with a different dark-mode policy.
    #[must_use]
    pub fn with_dark_mode(mut self, dark_mode: DarkModePolicy) -> Self {
        self.dark_mode = dark_mode;
        self
    }

    /// Return a copy with a different appearance preference (Plan §5.7).
    #[must_use]
    pub fn with_appearance(mut self, appearance: SystemAppearance) -> Self {
        self.appearance = appearance;
        self
    }

    /// Return a copy with a different code ligature policy (Plan §13.8).
    #[must_use]
    pub fn with_code_ligatures(mut self, code_ligatures: CodeLigatures) -> Self {
        self.code_ligatures = code_ligatures;
        self
    }

    /// Return a copy with a uniform typographic font scale applied to spacing tokens.
    #[must_use]
    pub fn with_font_scale(mut self, scale: FontScale) -> Self {
        self.spacing = self.spacing.with_font_scale(scale);
        self
    }

    /// Return a copy with larger text (18px / 12.375pt, 1.125x scale) for comfortable reading.
    #[must_use]
    pub fn with_larger_text(self) -> Self {
        self.with_font_scale(FontScale::Preset(TypeScalePreset::Large))
    }

    /// Parse one `[light:|dark:|both:]TOKEN=#HEX` color override specification.
    ///
    /// Accepts all [`ThemeColors::TOKEN_NAMES`] in `snake_case` or `kebab-case`
    /// and strict opaque `#RGB` or `#RRGGBB` ASCII hex colors.
    ///
    /// # Errors
    /// Returns [`crate::RenderError::InvalidInput`] with actionable guidance on
    /// missing `=`, invalid scope prefix, unknown token name, or malformed hex.
    pub fn parse_color_override(
        spec: &str,
    ) -> crate::Result<(ThemeColorScope, &'static str, String)> {
        let Some((raw_lhs, raw_hex)) = spec.split_once('=') else {
            return Err(crate::RenderError::InvalidInput(format!(
                "invalid --theme-color override {spec:?}; expected [light:|dark:|both:]TOKEN=#HEX (e.g. accent=#7c3aed)"
            )));
        };
        let lhs = raw_lhs.trim();
        let (scope, raw_token) = if let Some((raw_scope, token_part)) = lhs.split_once(':') {
            let scope = match raw_scope.trim().to_ascii_lowercase().as_str() {
                "light" => ThemeColorScope::Light,
                "dark" => ThemeColorScope::Dark,
                "both" => ThemeColorScope::Both,
                other => {
                    return Err(crate::RenderError::InvalidInput(format!(
                        "invalid theme color scope {other:?} in {spec:?}; expected `light:`, `dark:`, or `both:` (or omit prefix for the active palette)"
                    )));
                }
            };
            (scope, token_part)
        } else {
            (ThemeColorScope::Active, lhs)
        };
        let canonical = ThemeColors::canonical_token_name(raw_token).ok_or_else(|| {
            crate::RenderError::InvalidInput(format!(
                "unknown theme color token {:?} in {spec:?}; valid tokens (snake_case or kebab-case): {}",
                raw_token.trim(),
                ThemeColors::TOKEN_NAMES.join(", ")
            ))
        })?;
        let hex = ThemeColors::parse_hex_color(raw_hex)?;
        Ok((scope, canonical, hex))
    }

    /// Mutable handle to the palette returned by [`Self::effective_colors`] for
    /// static outputs (`effective_colors(false, false)`).
    fn active_colors_mut(&mut self) -> &mut ThemeColors {
        match self.appearance {
            SystemAppearance::Dark | SystemAppearance::HighContrastDark => &mut self.dark_colors,
            SystemAppearance::Auto
            | SystemAppearance::Light
            | SystemAppearance::Charcoal
            | SystemAppearance::HighContrastLight => &mut self.colors,
        }
    }

    fn apply_parsed_color_override(
        &mut self,
        scope: ThemeColorScope,
        token: &'static str,
        hex: String,
    ) {
        match scope {
            ThemeColorScope::Active => self.active_colors_mut().set_canonical_token(token, hex),
            ThemeColorScope::Light => self.colors.set_canonical_token(token, hex),
            ThemeColorScope::Dark => self.dark_colors.set_canonical_token(token, hex),
            ThemeColorScope::Both => {
                self.colors.set_canonical_token(token, hex.clone());
                self.dark_colors.set_canonical_token(token, hex);
            }
        }
    }

    /// Apply a single `[light:|dark:|both:]TOKEN=#HEX` override in place.
    ///
    /// Unqualified overrides update the active static palette selected by
    /// `self.appearance` (`dark_colors` for `Dark` and `HighContrastDark`, and
    /// `colors` for `Auto`, `Light`, `Charcoal`, and `HighContrastLight`).
    /// Under [`SystemAppearance::Auto`], unqualified overrides therefore move
    /// HTML `:root`, EPUB base CSS, PDF, and SVG together without overwriting
    /// `@media (prefers-color-scheme: dark)` (`dark_colors`); prefix with
    /// `dark:` or `both:` to customize the automatic dark palette as well.
    ///
    /// # Errors
    /// Returns [`crate::RenderError::InvalidInput`] without modifying `self` if
    /// `spec` is invalid.
    pub fn apply_color_override(&mut self, spec: &str) -> crate::Result<()> {
        let (scope, token, hex) = Self::parse_color_override(spec)?;
        self.apply_parsed_color_override(scope, token, hex);
        Ok(())
    }

    /// Apply a sequence of `[light:|dark:|both:]TOKEN=#HEX` overrides in order.
    ///
    /// Repeated overrides for the same palette and token are deterministic
    /// (last wins). All specifications are validated before mutating `self`, so
    /// an invalid entry never leaves `self` partially updated.
    ///
    /// # Errors
    /// Returns [`crate::RenderError::InvalidInput`] on the first invalid
    /// override.
    pub fn apply_color_overrides<I, S>(&mut self, specs: I) -> crate::Result<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut parsed = Vec::new();
        for spec in specs {
            parsed.push(Self::parse_color_override(spec.as_ref())?);
        }
        for (scope, token, hex) in parsed {
            self.apply_parsed_color_override(scope, token, hex);
        }
        Ok(())
    }

    /// Return a copy with `[light:|dark:|both:]TOKEN=#HEX` overrides applied in
    /// order (last wins).
    ///
    /// # Errors
    /// Returns [`crate::RenderError::InvalidInput`] if any override is invalid.
    pub fn with_color_overrides<I, S>(mut self, specs: I) -> crate::Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.apply_color_overrides(specs)?;
        Ok(self)
    }

    /// Resolve the effective active colour palette based on appearance policy and host state.
    #[must_use]
    pub fn effective_colors(
        &self,
        host_prefers_dark: bool,
        host_high_contrast: bool,
    ) -> &ThemeColors {
        match self.appearance {
            SystemAppearance::Light => &self.colors,
            SystemAppearance::Dark => &self.dark_colors,
            SystemAppearance::Charcoal => &self.colors,
            SystemAppearance::HighContrastLight => &self.colors,
            SystemAppearance::HighContrastDark => &self.dark_colors,
            SystemAppearance::Auto => {
                if host_high_contrast {
                    if host_prefers_dark {
                        &self.dark_colors
                    } else {
                        &self.colors
                    }
                } else if host_prefers_dark {
                    &self.dark_colors
                } else {
                    &self.colors
                }
            }
        }
    }

    /// Stable dependency-free JSON representation for CLI/config/WASM surfaces.
    #[must_use]
    pub fn to_config_json(&self) -> String {
        format!(
            "{{\"font\":\"{}\",\"mono_font\":\"{}\",\"code_theme\":\"{}\",\
             \"dark_mode\":\"{}\",\"appearance\":\"{}\",\"code_ligatures\":\"{}\",\
             \"colors\":{},\"dark_colors\":{},\"spacing\":{},\"page\":{}}}",
            self.font.as_str(),
            self.mono_font.as_str(),
            self.code_theme.as_str(),
            self.dark_mode.as_str(),
            self.appearance.as_str(),
            self.code_ligatures.as_str(),
            colors_json(&self.colors),
            colors_json(&self.dark_colors),
            spacing_json(&self.spacing),
            page_json(&self.page),
        )
    }

    /// CSS body font stack used as the fallback tail after the embedded
    /// `@font-face` subsets (which the HTML emitter now inlines): a high-quality
    /// system stack that keeps output dependency-free and attractive if a font
    /// fails to load.
    #[must_use]
    pub(crate) fn body_font_stack(&self) -> &'static str {
        match self.font {
            FontFamily::Sans => {
                "Inter, -apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, \
                 \"Helvetica Neue\", Arial, \"Noto Sans\", \"Noto Sans CJK SC\", \
                 \"Noto Sans CJK JP\", \"Noto Sans CJK KR\", \"PingFang SC\", \
                 \"Hiragino Sans\", \"Malgun Gothic\", sans-serif"
            }
            FontFamily::Serif => {
                "\"Source Serif 4\", Newsreader, \"Iowan Old Style\", \"Apple Garamond\", \
                 Georgia, Cambria, \"Times New Roman\", Times, \"Noto Serif CJK SC\", \
                 \"Noto Serif CJK JP\", \"Noto Serif CJK KR\", \"Source Han Serif\", \
                 \"Songti SC\", \"YuMincho\", serif"
            }
        }
    }

    /// CSS monospace stack for code.
    #[must_use]
    pub(crate) fn mono_font_stack(&self) -> &'static str {
        match self.mono_font {
            MonoFontFamily::Documentation => {
                "\"JetBrains Mono\", \"IBM Plex Mono\", \"SFMono-Regular\", \"SF Mono\", \
                 Menlo, Consolas, \"Liberation Mono\", monospace"
            }
        }
    }
}

fn colors_json(colors: &ThemeColors) -> String {
    format!(
        "{{\"fg\":\"{}\",\"fg_muted\":\"{}\",\"bg\":\"{}\",\"bg_subtle\":\"{}\",\
         \"border\":\"{}\",\"border_muted\":\"{}\",\"code_bg\":\"{}\",\"stripe\":\"{}\",\
         \"quote_fg\":\"{}\",\"quote_bar\":\"{}\",\"accent\":\"{}\",\
         \"selection_bg\":\"{}\",\"selection_fg\":\"{}\",\
         \"search_match_bg\":\"{}\",\"search_match_fg\":\"{}\",\
         \"directory_border\":\"{}\",\
         \"diagnostic_error\":\"{}\",\"diagnostic_warning\":\"{}\",\"diagnostic_info\":\"{}\"}}",
        json_escape(&colors.fg),
        json_escape(&colors.fg_muted),
        json_escape(&colors.bg),
        json_escape(&colors.bg_subtle),
        json_escape(&colors.border),
        json_escape(&colors.border_muted),
        json_escape(&colors.code_bg),
        json_escape(&colors.stripe),
        json_escape(&colors.quote_fg),
        json_escape(&colors.quote_bar),
        json_escape(&colors.accent),
        json_escape(&colors.selection_bg),
        json_escape(&colors.selection_fg),
        json_escape(&colors.search_match_bg),
        json_escape(&colors.search_match_fg),
        json_escape(&colors.directory_border),
        json_escape(&colors.diagnostic_error),
        json_escape(&colors.diagnostic_warning),
        json_escape(&colors.diagnostic_info),
    )
}

fn spacing_json(spacing: &ThemeSpacing) -> String {
    format!(
        "{{\"base_px\":{},\"max_width_px\":{},\"line_height\":{},\"radius_px\":{},\
         \"table_cell_padding_y_em\":{},\"table_cell_padding_x_em\":{}}}",
        spacing.base_px,
        spacing.max_width_px,
        json_num(spacing.line_height),
        spacing.radius_px,
        json_num(spacing.table_cell_padding_y_em),
        json_num(spacing.table_cell_padding_x_em),
    )
}

fn page_json(page: &PageStyle) -> String {
    let mut json = format!(
        "{{\"size\":{{\"name\":\"{}\",\"width_pt\":{},\"height_pt\":{}}},\
         \"margins\":{{\"top_pt\":{},\"right_pt\":{},\"bottom_pt\":{},\"left_pt\":{}}}}}",
        json_escape(page.size.name),
        json_num(page.size.width_pt),
        json_num(page.size.height_pt),
        json_num(page.margins.top_pt),
        json_num(page.margins.right_pt),
        json_num(page.margins.bottom_pt),
        json_num(page.margins.left_pt),
    );
    if let Some(grid) = page.baseline_grid {
        json.pop();
        json.push_str(&format!(
            ",\"baseline_grid_pt\":{}}}",
            grid.spacing_points()
        ));
    }
    json
}

fn json_num(value: f32) -> String {
    // A non-finite value would serialize to the bare tokens `NaN`/`inf`/`-inf`,
    // which are invalid JSON. A library caller can place such a value in a
    // directly-constructed Theme, so fold it to `0` (matching the HTML writer's
    // `css_num`) rather than emit a document that no JSON parser accepts.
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
    use super::json_num;

    #[test]
    fn json_num_folds_non_finite_to_zero_and_keeps_finite() {
        // A non-finite float would otherwise serialize to the invalid JSON tokens
        // `NaN`/`inf`/`-inf`; fold them to `0` so `to_config_json` always parses.
        assert_eq!(json_num(f32::NAN), "0");
        assert_eq!(json_num(f32::INFINITY), "0");
        assert_eq!(json_num(f32::NEG_INFINITY), "0");
        // Finite values are unchanged (trailing zeros trimmed).
        assert_eq!(json_num(72.0), "72");
        assert_eq!(json_num(1.5), "1.5");
        assert_eq!(json_num(0.0), "0");
    }
}

/// Materialized typographic scale for one PDF render, in points.
///
/// Single source of truth for PDF heading/body/code/table sizes. The default
/// reproduces the historical hard-coded ladder byte-for-byte; explicit
/// overrides harmonize the whole hierarchy around them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TypeScale {
    /// Heading sizes for levels 1..=6 (H1 first).
    pub h: [f32; 6],
    /// Body paragraph size.
    pub body: f32,
    /// Monospace code size.
    pub code: f32,
    /// Nominal table cell size before adaptive scaling.
    pub table: f32,
}

/// Clamp bounds for caller-supplied typography overrides.
pub const BASE_FONT_SIZE_MIN_PT: f32 = 6.0;
pub const BASE_FONT_SIZE_MAX_PT: f32 = 24.0;
pub const HEADING_SCALE_MIN: f32 = 1.05;
pub const HEADING_SCALE_MAX: f32 = 2.0;
/// Bounds for [`TypeScale::resolve_with_h1`]'s H1 size, as a multiple of the
/// body size. The historical anchor is `24 / 11` (about 2.18).
pub const H1_SCALE_MIN: f32 = 1.0;
pub const H1_SCALE_MAX: f32 = 4.0;
pub const TABLE_FONT_SIZE_FLOOR_PT: f32 = 5.0;

impl Default for TypeScale {
    fn default() -> Self {
        Self {
            h: [24.0, 19.0, 16.0, 13.5, 12.0, 11.0],
            body: 11.0,
            code: 9.5,
            table: 10.0,
        }
    }
}

impl TypeScale {
    /// Resolve effective sizes from optional `PdfOptions` overrides.
    ///
    /// * All-`None` reproduces [`TypeScale::default`] exactly so existing
    ///   renders stay byte-identical.
    /// * `base_font_size` alone rescales every entry by its ratio to the
    ///   11 pt default body.
    /// * Adding a `heading_scale` rebuilds the heading ladder geometrically
    ///   from an H1 anchor of `(24/11) x base`; each next level divides by
    ///   the ratio and floors at [`BASE_FONT_SIZE_MIN_PT`], giving the Major
    ///   Third / Perfect Fourth hierarchies the typography bead calls for.
    /// * `table_font_size` overrides the nominal table size directly, clamped
    ///   into `[TABLE_FONT_SIZE_FLOOR_PT, base]`.
    #[must_use]
    pub fn resolve(
        base_font_size: Option<f32>,
        heading_scale: Option<f32>,
        table_font_size: Option<f32>,
    ) -> Self {
        Self::resolve_with_h1(base_font_size, heading_scale, table_font_size, None)
    }

    /// [`Self::resolve`] with an optional H1 size, as a multiple of the body
    /// size (clamped to [`H1_SCALE_MIN`]..=[`H1_SCALE_MAX`]). `None` keeps the
    /// `24 / 11` anchor and is identical to [`Self::resolve`].
    ///
    /// With a `heading_scale`, the ladder starts at the new H1 and divides by
    /// that ratio at each level, never below the body size. Without one, H2..H5 fall
    /// geometrically from H1 to H6 = body, so the hierarchy stays strictly
    /// ordered however small H1 is (at `1.0` every heading is body size).
    #[must_use]
    pub fn resolve_with_h1(
        base_font_size: Option<f32>,
        heading_scale: Option<f32>,
        table_font_size: Option<f32>,
        h1_scale: Option<f32>,
    ) -> Self {
        let d = Self::default();
        let base = base_font_size
            .filter(|x| x.is_finite())
            .unwrap_or(d.body)
            .clamp(BASE_FONT_SIZE_MIN_PT, BASE_FONT_SIZE_MAX_PT);
        let proportion = base / d.body;
        let table = table_font_size
            .filter(|x| x.is_finite())
            .unwrap_or(d.table * proportion)
            .clamp(TABLE_FONT_SIZE_FLOOR_PT, base);
        let h1 = h1_scale
            .filter(|x| x.is_finite())
            .map(|r| r.clamp(H1_SCALE_MIN, H1_SCALE_MAX) * base);
        let heading_ratio = heading_scale
            .filter(|x| x.is_finite())
            .map(|r| r.clamp(HEADING_SCALE_MIN, HEADING_SCALE_MAX));
        if let (Some(h1), None) = (h1, heading_ratio) {
            let step = (h1 / base).powf(1.0 / 5.0);
            let mut h = [h1; 6];
            for (level, slot) in h.iter_mut().enumerate().skip(1) {
                *slot = h1 / step.powi(level as i32);
            }
            h[5] = base;
            return Self {
                h,
                body: base,
                code: d.code * proportion,
                table,
            };
        }
        match heading_ratio {
            None => Self {
                h: d.h.map(|size| size * proportion),
                body: base,
                code: d.code * proportion,
                table,
            },
            Some(ratio) => {
                let mut prev = h1.unwrap_or(d.h[0] * proportion);
                // A chosen H1 keeps every lower heading at least body size;
                // the ratio-only ladder keeps its historical 6 pt floor.
                let floor = if h1.is_some() {
                    base
                } else {
                    BASE_FONT_SIZE_MIN_PT
                };
                let mut h = [prev; 6];
                for slot in h.iter_mut().skip(1) {
                    prev = (prev / ratio).max(floor);
                    *slot = prev;
                }
                Self {
                    h,
                    body: base,
                    code: d.code * proportion,
                    table,
                }
            }
        }
    }
}

/// Named typographic scale presets for uniform, anti-aliased type sizing across HTML and PDF.
///
/// Each preset scales the entire typographic ladder (body, headings H1–H6, code,
/// tables, line heights, and layout measure) proportionally without subpixel
/// aliasing or layout distortion.
///
/// Presets:
/// - `ExtraSmall` (`xs`, `0.75x`): 12px HTML / 8.25pt PDF
/// - `Small` (`sm`, `compact`, `0.875x`): 14px HTML / 9.625pt PDF
/// - `Medium` (`md`, `default`, `normal`, `1.0x`): 16px HTML / 11.0pt PDF
/// - `Large` (`lg`, `large`, `1.125x`): 18px HTML / 12.375pt PDF
/// - `ExtraLarge` (`xl`, `1.25x`): 20px HTML / 13.75pt PDF
/// - `Huge` (`2xl`, `1.5x`): 24px HTML / 16.5pt PDF
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypeScalePreset {
    /// 0.75x scale (12px HTML / 8.25pt PDF).
    ExtraSmall,
    /// 0.875x scale (14px HTML / 9.625pt PDF).
    Small,
    /// 1.0x scale (16px HTML / 11.0pt PDF).
    #[default]
    Medium,
    /// 1.125x scale (18px HTML / 12.375pt PDF).
    Large,
    /// 1.25x scale (20px HTML / 13.75pt PDF).
    ExtraLarge,
    /// 1.5x scale (24px HTML / 16.5pt PDF).
    Huge,
}

impl TypeScalePreset {
    /// All named presets in increasing scale order.
    pub const ALL: [Self; 6] = [
        Self::ExtraSmall,
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::ExtraLarge,
        Self::Huge,
    ];

    /// Parse stable preset spelling or shorthand (`xs`, `sm`, `compact`, `md`, `normal`, `default`, `lg`, `xl`, `2xl`, `huge`).
    #[inline]
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("xs")
            || t.eq_ignore_ascii_case("x-small")
            || t.eq_ignore_ascii_case("extra-small")
            || t.eq_ignore_ascii_case("extrasmall")
            || t.eq_ignore_ascii_case("tiny")
        {
            Some(Self::ExtraSmall)
        } else if t.eq_ignore_ascii_case("sm")
            || t.eq_ignore_ascii_case("small")
            || t.eq_ignore_ascii_case("compact")
        {
            Some(Self::Small)
        } else if t.eq_ignore_ascii_case("md")
            || t.eq_ignore_ascii_case("medium")
            || t.eq_ignore_ascii_case("normal")
            || t.eq_ignore_ascii_case("default")
            || t.eq_ignore_ascii_case("regular")
            || t.eq_ignore_ascii_case("standard")
        {
            Some(Self::Medium)
        } else if t.eq_ignore_ascii_case("lg")
            || t.eq_ignore_ascii_case("large")
            || t.eq_ignore_ascii_case("comfortable")
        {
            Some(Self::Large)
        } else if t.eq_ignore_ascii_case("xl")
            || t.eq_ignore_ascii_case("x-large")
            || t.eq_ignore_ascii_case("extra-large")
            || t.eq_ignore_ascii_case("extralarge")
        {
            Some(Self::ExtraLarge)
        } else if t.eq_ignore_ascii_case("2xl")
            || t.eq_ignore_ascii_case("xxl")
            || t.eq_ignore_ascii_case("huge")
            || t.eq_ignore_ascii_case("display")
        {
            Some(Self::Huge)
        } else {
            None
        }
    }

    /// Stable CLI/config/JSON spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExtraSmall => "xs",
            Self::Small => "sm",
            Self::Medium => "md",
            Self::Large => "lg",
            Self::ExtraLarge => "xl",
            Self::Huge => "2xl",
        }
    }

    /// Descriptive human-readable label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ExtraSmall => "Extra Small (75%)",
            Self::Small => "Small / Compact (87.5%)",
            Self::Medium => "Medium / Default (100%)",
            Self::Large => "Large (112.5%)",
            Self::ExtraLarge => "Extra Large (125%)",
            Self::Huge => "Huge (150%)",
        }
    }

    /// Proportional scale factor.
    #[must_use]
    pub const fn scale_factor(self) -> f32 {
        match self {
            Self::ExtraSmall => 0.75,
            Self::Small => 0.875,
            Self::Medium => 1.0,
            Self::Large => 1.125,
            Self::ExtraLarge => 1.25,
            Self::Huge => 1.5,
        }
    }

    /// Crisp HTML root font size in CSS pixels (snapped to whole integer pixels to prevent text aliasing).
    #[must_use]
    pub const fn html_base_px(self) -> u16 {
        match self {
            Self::ExtraSmall => 12,
            Self::Small => 14,
            Self::Medium => 16,
            Self::Large => 18,
            Self::ExtraLarge => 20,
            Self::Huge => 24,
        }
    }

    /// Nominal PDF body font size in points.
    #[must_use]
    pub const fn pdf_base_pt(self) -> f32 {
        match self {
            Self::ExtraSmall => 8.25,
            Self::Small => 9.625,
            Self::Medium => 11.0,
            Self::Large => 12.375,
            Self::ExtraLarge => 13.75,
            Self::Huge => 16.5,
        }
    }
}

/// Typographic scale configuration, either a named preset or a custom multiplier / size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FontScale {
    /// One of the standard named presets.
    Preset(TypeScalePreset),
    /// Custom positive multiplier (e.g. 1.25 = 125%).
    Factor(f32),
}

impl Default for FontScale {
    fn default() -> Self {
        Self::Preset(TypeScalePreset::Medium)
    }
}

impl FontScale {
    /// Parse a font scale string (preset name, percentage like `125%`, decimal like `1.2`, or `px`/`pt` values).
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(preset) = TypeScalePreset::parse(trimmed) {
            return Some(Self::Preset(preset));
        }
        if let Some(pct) = trimmed.strip_suffix('%')
            && let Ok(val) = pct.trim().parse::<f32>()
            && val.is_finite()
            && val > 0.0
        {
            return Some(Self::from_factor(val / 100.0));
        }
        if let Some(rem) = trimmed.strip_suffix("rem")
            && let Ok(val) = rem.trim().parse::<f32>()
            && val.is_finite()
            && val > 0.0
        {
            return Some(Self::from_factor(val));
        }
        if let Some(em) = trimmed.strip_suffix("em")
            && let Ok(val) = em.trim().parse::<f32>()
            && val.is_finite()
            && val > 0.0
        {
            return Some(Self::from_factor(val));
        }
        if let Some(px) = trimmed.strip_suffix("px")
            && let Ok(val) = px.trim().parse::<f32>()
            && val.is_finite()
            && val > 0.0
        {
            return Some(Self::from_factor(val / 16.0));
        }
        if let Some(pt) = trimmed.strip_suffix("pt")
            && let Ok(val) = pt.trim().parse::<f32>()
            && val.is_finite()
            && val > 0.0
        {
            return Some(Self::from_factor(val / 11.0));
        }
        if let Ok(val) = trimmed.parse::<f32>()
            && val.is_finite()
            && val > 0.0
        {
            return Some(Self::from_factor(val));
        }
        None
    }

    /// Construct a font scale from a custom float factor.
    #[must_use]
    pub fn from_factor(factor: f32) -> Self {
        if !factor.is_finite() || factor <= 0.0 {
            return Self::Preset(TypeScalePreset::Medium);
        }
        let clamped = factor.clamp(0.5, 3.0);
        for preset in TypeScalePreset::ALL {
            if (preset.scale_factor() - clamped).abs() < 1e-4 {
                return Self::Preset(preset);
            }
        }
        Self::Factor(clamped)
    }

    /// Proportional scale factor.
    #[must_use]
    pub fn scale_factor(self) -> f32 {
        match self {
            Self::Preset(p) => p.scale_factor(),
            Self::Factor(f) => {
                if f.is_finite() && f > 0.0 {
                    f.clamp(0.5, 3.0)
                } else {
                    1.0
                }
            }
        }
    }

    /// HTML base font size in pixels, snapped to clean whole pixels to prevent antialiasing blur.
    #[must_use]
    pub fn html_base_px(self) -> f32 {
        match self {
            Self::Preset(p) => p.html_base_px() as f32,
            Self::Factor(_) => {
                let factor = self.scale_factor();
                let raw = 16.0 * factor;
                raw.round().clamp(8.0, 48.0)
            }
        }
    }

    /// PDF base font size in points (clamped to [6, 24]).
    #[must_use]
    pub fn pdf_base_pt(self) -> f32 {
        match self {
            Self::Preset(p) => p.pdf_base_pt(),
            Self::Factor(_) => {
                let factor = self.scale_factor();
                (11.0 * factor).clamp(BASE_FONT_SIZE_MIN_PT, BASE_FONT_SIZE_MAX_PT)
            }
        }
    }

    /// Scale a `Theme` in place (spacing base_px, max_width_px, etc.).
    #[must_use]
    pub fn apply_to_theme(self, mut theme: Theme) -> Theme {
        let factor = self.scale_factor();
        theme.spacing.base_px = self.html_base_px().round() as u16;
        theme.spacing.max_width_px = ((760.0 * factor).round() as u16).max(400);
        theme
    }
}

#[cfg(test)]
mod type_scale_tests {
    use super::*;

    #[test]
    fn all_none_reproduces_legacy_ladder_exactly() {
        assert_eq!(TypeScale::resolve(None, None, None), TypeScale::default());
    }

    #[test]
    fn non_finite_overrides_fall_back_to_defaults() {
        assert_eq!(
            TypeScale::resolve(Some(f32::NAN), Some(f32::INFINITY), Some(f32::NEG_INFINITY)),
            TypeScale::default()
        );
    }

    #[test]
    fn base_override_rescales_whole_hierarchy_proportionally() {
        let s = TypeScale::resolve(Some(16.5), None, None);
        assert_eq!(s.body, 16.5);
        assert!((s.h[0] - 36.0).abs() < 1e-4); // 24 * 1.5
        assert!((s.code - 14.25).abs() < 1e-4); // 9.5 * 1.5
        assert!((s.table - 15.0).abs() < 1e-4); // 10 * 1.5
    }

    #[test]
    fn heading_scale_builds_monotone_geometric_ladder() {
        let s = TypeScale::resolve(Some(10.0), Some(1.25), None);
        // H1 anchor is (24/11) x 10.
        assert!((s.h[0] - 240.0 / 11.0).abs() < 1e-4);
        for pair in s.h.windows(2) {
            assert!(pair[0] > pair[1], "headings must strictly decrease");
        }
        assert!((s.h[1] - s.h[0] / 1.25).abs() < 1e-4);
        // Table defaults track the base proportion within documented bounds.
        assert!((s.table - 10.0 * (10.0 / 11.0)).abs() < 1e-4);
    }

    #[test]
    fn h1_scale_sets_the_title_size_and_keeps_the_ladder_ordered() {
        for (base, heading) in [
            (Some(12.0), None),
            (None, Some(1.25)),
            (Some(9.0), Some(1.1)),
        ] {
            assert_eq!(
                TypeScale::resolve_with_h1(base, heading, None, None),
                TypeScale::resolve(base, heading, None),
                "no H1 override is the historical ladder"
            );
        }
        // Alone, H1 = 1.6 x 12 and the ladder falls geometrically to body.
        let s = TypeScale::resolve_with_h1(Some(12.0), None, None, Some(1.6));
        assert!((s.h[0] - 19.2).abs() < 1e-4);
        assert_eq!(s.h[5], 12.0);
        for pair in s.h.windows(2) {
            assert!(pair[0] > pair[1], "{:?}", s.h);
        }
        let step = s.h[0] / s.h[1];
        assert!(
            (s.h[3] / s.h[4] - step).abs() < 1e-4,
            "geometric: {:?}",
            s.h
        );
        // With a heading ratio, the ladder divides by it from the new H1.
        let s = TypeScale::resolve_with_h1(Some(12.0), Some(1.15), None, Some(1.8));
        assert!((s.h[0] - 21.6).abs() < 1e-4);
        assert!((s.h[1] - 21.6 / 1.15).abs() < 1e-4);
        // A small H1 with a steep ratio stops at body size instead of
        // setting lower headings smaller than the text under them.
        let s = TypeScale::resolve_with_h1(Some(11.0), Some(1.2), None, Some(1.0));
        assert_eq!(s.h, [11.0; 6], "{:?}", s.h);
        let s = TypeScale::resolve_with_h1(Some(11.0), Some(1.2), None, Some(1.5));
        assert!((s.h[1] - 16.5 / 1.2).abs() < 1e-4);
        assert!(s.h.iter().all(|size| *size >= 11.0), "{:?}", s.h);
        // Clamped to [1, 4]; at 1.0 every heading is body size.
        let flat = TypeScale::resolve_with_h1(Some(10.0), None, None, Some(0.2));
        assert!(
            flat.h.iter().all(|&size| (size - 10.0).abs() < 1e-4),
            "{:?}",
            flat.h
        );
        let big = TypeScale::resolve_with_h1(Some(10.0), None, None, Some(9.0));
        assert!((big.h[0] - 40.0).abs() < 1e-4);
        let nan = TypeScale::resolve_with_h1(Some(10.0), None, None, Some(f32::NAN));
        assert_eq!(nan, TypeScale::resolve(Some(10.0), None, None));
    }

    #[test]
    fn overrides_clamp_into_documented_bounds() {
        let tiny = TypeScale::resolve(Some(1.0), Some(9.9), Some(0.5));
        assert_eq!(tiny.body, BASE_FONT_SIZE_MIN_PT);
        assert_eq!(tiny.h[3], BASE_FONT_SIZE_MIN_PT);
        assert_eq!(tiny.table, TABLE_FONT_SIZE_FLOOR_PT);
        let huge = TypeScale::resolve(Some(99.0), Some(0.0), Some(99.0));
        assert_eq!(huge.body, BASE_FONT_SIZE_MAX_PT);
        assert!(
            (huge.h[0] - TypeScale::default().h[0] * (BASE_FONT_SIZE_MAX_PT / 11.0)).abs() < 1e-3
        );
    }

    #[test]
    fn type_scale_presets_parse_and_scale_cleanly() {
        assert_eq!(
            TypeScalePreset::parse("xs"),
            Some(TypeScalePreset::ExtraSmall)
        );
        assert_eq!(TypeScalePreset::parse("sm"), Some(TypeScalePreset::Small));
        assert_eq!(
            TypeScalePreset::parse("compact"),
            Some(TypeScalePreset::Small)
        );
        assert_eq!(TypeScalePreset::parse("md"), Some(TypeScalePreset::Medium));
        assert_eq!(
            TypeScalePreset::parse("default"),
            Some(TypeScalePreset::Medium)
        );
        assert_eq!(TypeScalePreset::parse("lg"), Some(TypeScalePreset::Large));
        assert_eq!(
            TypeScalePreset::parse("xl"),
            Some(TypeScalePreset::ExtraLarge)
        );
        assert_eq!(TypeScalePreset::parse("2xl"), Some(TypeScalePreset::Huge));

        for preset in TypeScalePreset::ALL {
            let scale = FontScale::Preset(preset);
            assert!(scale.html_base_px() >= 12.0 && scale.html_base_px() <= 24.0);
            assert!(scale.pdf_base_pt() >= 8.0 && scale.pdf_base_pt() <= 17.0);
            let theme = scale.apply_to_theme(Theme::default());
            assert_eq!(theme.spacing.base_px as f32, scale.html_base_px());
        }
    }

    #[test]
    fn font_scale_parsing_handles_percentages_and_numbers() {
        assert_eq!(
            FontScale::parse("125%"),
            Some(FontScale::Preset(TypeScalePreset::ExtraLarge))
        );
        assert_eq!(
            FontScale::parse("75%"),
            Some(FontScale::Preset(TypeScalePreset::ExtraSmall))
        );
        assert_eq!(
            FontScale::parse("1.5"),
            Some(FontScale::Preset(TypeScalePreset::Huge))
        );
        assert_eq!(
            FontScale::parse("18px"),
            Some(FontScale::Preset(TypeScalePreset::Large))
        );
        assert_eq!(
            FontScale::parse("1.25rem"),
            Some(FontScale::Preset(TypeScalePreset::ExtraLarge))
        );
        assert_eq!(
            FontScale::parse("0.75em"),
            Some(FontScale::Preset(TypeScalePreset::ExtraSmall))
        );
    }

    #[test]
    fn font_scale_non_finite_inputs_gracefully_default() {
        assert_eq!(
            FontScale::from_factor(f32::NAN),
            FontScale::Preset(TypeScalePreset::Medium)
        );
        assert_eq!(
            FontScale::from_factor(f32::INFINITY),
            FontScale::Preset(TypeScalePreset::Medium)
        );
        assert_eq!(
            FontScale::from_factor(0.0),
            FontScale::Preset(TypeScalePreset::Medium)
        );
        assert_eq!(
            FontScale::from_factor(-1.5),
            FontScale::Preset(TypeScalePreset::Medium)
        );
        assert_eq!(FontScale::parse(""), None);
        assert_eq!(FontScale::parse("   "), None);
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod color_override_tests {
    use super::*;

    #[test]
    fn set_token_supports_every_token_in_snake_and_kebab_case() {
        let mut colors = ThemeColors::light();
        for (index, &token) in ThemeColors::TOKEN_NAMES.iter().enumerate() {
            let hex = format!("#{:02x}{:02x}{:02x}", index + 1, index + 20, index + 40);
            colors.set_token(token, &hex).unwrap();
            assert_eq!(colors.get_token(token), Some(hex.as_str()));

            let kebab = token.replace('_', "-");
            let upper_hex = format!("#{:02X}{:02X}{:02X}", index + 50, index + 60, index + 70);
            colors.set_token(&kebab, &upper_hex).unwrap();
            assert_eq!(
                colors.get_token(&kebab),
                Some(upper_hex.to_ascii_lowercase().as_str())
            );
            assert_eq!(
                colors.get_token(token),
                Some(upper_hex.to_ascii_lowercase().as_str())
            );
        }
        // Short #RGB hex is accepted and canonicalized to lowercase.
        colors.set_token("CODE-BG", "#AbC").unwrap();
        assert_eq!(colors.code_bg, "#abc");
    }

    #[test]
    fn set_token_and_override_reject_malformed_inputs_without_mutating() {
        let original_colors = ThemeColors::light();
        let mut colors = original_colors.clone();
        for bad_hex in [
            "",
            "#",
            "ff00aa",
            "#12",
            "#1234",
            "#12345",
            "#1234567",
            "#12345678",
            "#gggggg",
            "#12 345",
            "red",
            "rgb(1,2,3)",
            "#fff; color: red",
        ] {
            let err = colors.set_token("accent", bad_hex).unwrap_err();
            assert!(
                err.to_string().contains("#RGB") && err.to_string().contains("#RRGGBB"),
                "expected clear hex guidance for {bad_hex:?}, got: {err}"
            );
            assert_eq!(colors, original_colors);
        }

        for bad_token in ["", "bogus", "code--bg", "fg_muted_", "accent "] {
            if bad_token == "accent " {
                // Trailing whitespace around a valid token trims cleanly.
                continue;
            }
            let err = colors.set_token(bad_token, "#112233").unwrap_err();
            assert!(
                err.to_string().contains("valid tokens") && err.to_string().contains("code_bg"),
                "expected valid token listing for {bad_token:?}, got: {err}"
            );
            assert_eq!(colors, original_colors);
        }

        // Transactional batch validation: second invalid entry leaves Theme untouched.
        let original_theme = Theme::default();
        let mut theme = original_theme.clone();
        for bad_spec in [
            "accent",
            "= #112233",
            "neon:accent=#112233",
            "accent=#11223344",
            "unknown=#112233",
        ] {
            let err = theme
                .apply_color_overrides(["accent=#7c3aed", bad_spec])
                .unwrap_err();
            assert!(!err.to_string().is_empty());
            assert_eq!(
                theme, original_theme,
                "failed spec {bad_spec:?} mutated theme"
            );
        }
    }

    #[test]
    fn overrides_respect_appearance_and_explicit_scopes() {
        // Auto: unqualified updates active static/light palette without breaking dark contrast.
        let auto = Theme::default()
            .with_color_overrides(["bg=#faf5eb", "accent=#7c3aed"])
            .unwrap();
        assert_eq!(auto.colors.bg, "#faf5eb");
        assert_eq!(auto.colors.accent, "#7c3aed");
        assert_eq!(auto.dark_colors, ThemeColors::dark());

        // Auto with explicit dark: and both: scopes.
        let auto_scoped = Theme::default()
            .with_color_overrides([
                "light:bg=#fffdf7",
                "dark:bg=#111318",
                "both:accent=#7c3aed",
                "dark:accent=#c084fc",
            ])
            .unwrap();
        assert_eq!(auto_scoped.colors.bg, "#fffdf7");
        assert_eq!(auto_scoped.dark_colors.bg, "#111318");
        assert_eq!(auto_scoped.colors.accent, "#7c3aed");
        assert_eq!(auto_scoped.dark_colors.accent, "#c084fc");

        // Dark and HighContrastDark: unqualified targets dark_colors (active static palette).
        for appearance in [SystemAppearance::Dark, SystemAppearance::HighContrastDark] {
            let theme = Theme::for_appearance(appearance)
                .with_color_overrides(["accent=#ff55aa", "code-bg=#1b2028"])
                .unwrap();
            assert_eq!(theme.effective_colors(false, false).accent, "#ff55aa");
            assert_eq!(theme.effective_colors(false, false).code_bg, "#1b2028");
            assert_eq!(theme.dark_colors.accent, "#ff55aa");
            assert_eq!(theme.dark_colors.code_bg, "#1b2028");
        }

        // Light, Charcoal, HighContrastLight: unqualified targets colors (active static palette).
        for appearance in [
            SystemAppearance::Light,
            SystemAppearance::Charcoal,
            SystemAppearance::HighContrastLight,
        ] {
            let theme = Theme::for_appearance(appearance)
                .with_color_overrides(["accent=#008855", "quote-bar=#008855"])
                .unwrap();
            assert_eq!(theme.effective_colors(false, false).accent, "#008855");
            assert_eq!(theme.effective_colors(false, false).quote_bar, "#008855");
            assert_eq!(theme.colors.accent, "#008855");
        }

        // Repeated overrides are deterministic (last wins).
        let repeated = Theme::default()
            .with_color_overrides(["accent=#111111", "accent=#222222", "accent=#333333"])
            .unwrap();
        assert_eq!(repeated.colors.accent, "#333333");
    }
}
