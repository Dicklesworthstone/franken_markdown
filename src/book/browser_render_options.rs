//! Transactional admission for the reusable book's PDF publishing options.
//! Validation builds a small candidate, never clones retained fonts or images.

#[path = "browser_archival.rs"]
mod archival;

use crate::wasm::WasmRenderOptions;
use crate::{PdfRunningBand, PdfRunningContent, RenderError, Result};

fn invalid(message: impl Into<String>) -> RenderError {
    RenderError::InvalidInput(message.into())
}

fn size(value: Option<f64>, name: &str, min: f64, max: f64) -> Result<Option<f32>> {
    value
        .map(|value| {
            if !value.is_finite() || !(min..=max).contains(&value) {
                return Err(invalid(format!(
                    "{name} must be finite and in {min}..={max}"
                )));
            }
            Ok(value as f32)
        })
        .transpose()
}

fn integer(value: Option<f64>, name: &str, min: u64, max: u64) -> Result<Option<u64>> {
    value
        .map(|value| {
            if !value.is_finite()
                || value.fract() != 0.0
                || !(min as f64..=max as f64).contains(&value)
            {
                return Err(invalid(format!(
                    "{name} must be an integer in {min}..={max}"
                )));
            }
            Ok(value as u64)
        })
        .transpose()
}

/// Validated, replace-all publishing settings. Presentation/asset/source state
/// outside this profile is not reset when it is committed.
pub(super) struct PdfSettings(WasmRenderOptions);

impl PdfSettings {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        typography: Option<&str>,
        base_font_size: Option<f64>,
        heading_scale: Option<f64>,
        table_font_size: Option<f64>,
        toc_depth: Option<f64>,
        fit_to_pages: Option<f64>,
        code_line_numbers: bool,
        metadata_epoch_seconds: Option<f64>,
        running_slots: Vec<String>,
        header_rule: bool,
        footer_rule: bool,
        skip_first_page: bool,
    ) -> Result<Self> {
        if typography.is_some_and(|text| text.len() > 256) {
            return Err(invalid("typography is limited to 256 UTF-8 bytes"));
        }
        let mut candidate = WasmRenderOptions::default();
        // The shared token parser can mutate before encountering an unknown
        // token. Run it on this candidate, NEVER the retained book options.
        candidate
            .apply_typography_tokens(typography)
            .map_err(invalid)?;
        candidate.base_font_size = size(base_font_size, "baseFontSize", 6.0, 24.0)?;
        candidate.heading_scale = size(heading_scale, "headingScale", 1.05, 2.0)?;
        candidate.table_font_size = size(table_font_size, "tableFontSize", 5.0, 24.0)?;
        candidate.toc_depth = integer(toc_depth, "tocDepth", 1, 6)?.map(|n| n as u8);
        candidate.fit_to_pages =
            integer(fit_to_pages, "fitToPages", 1, u64::from(u32::MAX))?.map(|n| n as usize);
        candidate.code_line_numbers = code_line_numbers;
        candidate.metadata_epoch_seconds = integer(
            metadata_epoch_seconds,
            "metadataEpochSeconds",
            0,
            9_007_199_254_740_991,
        )?;
        if !running_slots.is_empty() && running_slots.len() != 6 {
            return Err(invalid(
                "running slots must be empty or exactly six templates",
            ));
        }
        if running_slots.iter().any(|slot| slot.len() > 4096) {
            return Err(invalid("each running slot is limited to 4096 UTF-8 bytes"));
        }
        let mut slots = running_slots
            .into_iter()
            .map(|slot| (!slot.is_empty()).then_some(slot));
        let mut band = |rule| PdfRunningBand {
            left: slots.next().flatten(),
            center: slots.next().flatten(),
            right: slots.next().flatten(),
            rule,
            image: None,
        };
        candidate.running = PdfRunningContent {
            header: band(header_rule),
            footer: band(footer_rule),
            skip_first_page,
        };
        Ok(Self(candidate))
    }

    /// Admit image references on the candidate before the replace-all commit.
    /// Bytes remain in the existing host asset store and are decoded at render.
    pub(super) fn with_running_images(
        mut self,
        destinations: Vec<String>,
        positions: Vec<u32>,
        heights: Vec<u32>,
    ) -> Result<Self> {
        let [header, footer] =
            crate::wasm::running_images_from_abi(destinations, positions, heights)
                .map_err(invalid)?;
        self.0.running.header.image = header;
        self.0.running.footer.image = footer;
        Ok(self)
    }

    /// Retained page settings are outside this replace-all profile. Reject a
    /// fitting target that would violate its grid before committing any field.
    pub(super) fn with_grid(self, grid: Option<crate::BaselineGrid>) -> Result<Self> {
        grid_fit(grid, self.0.fit_to_pages)?;
        Ok(self)
    }

    /// Infallible commit after all fields have been admitted. No asset copies,
    /// source changes, theme resets, or increment to the source revision.
    pub(super) fn apply(self, options: &mut WasmRenderOptions) {
        let candidate = self.0;
        options.gradual_demerits = candidate.gradual_demerits;
        options.river_penalty = candidate.river_penalty;
        options.ragged_right = candidate.ragged_right;
        options.pareto_line_breaking = candidate.pareto_line_breaking;
        options.optimal_pagination = candidate.optimal_pagination;
        options.strict_pagination = candidate.strict_pagination;
        options.footnote_backlinks = candidate.footnote_backlinks;
        options.split_footnotes = candidate.split_footnotes;
        options.use_theme_spacing = candidate.use_theme_spacing;
        options.pdf_line_height = candidate.pdf_line_height;
        options.pdf_table_cell_padding_x_em = candidate.pdf_table_cell_padding_x_em;
        options.pdf_table_cell_padding_y_em = candidate.pdf_table_cell_padding_y_em;
        options.microtype = candidate.microtype;
        options.base_font_size = candidate.base_font_size;
        options.heading_scale = candidate.heading_scale;
        options.table_font_size = candidate.table_font_size;
        options.toc_depth = candidate.toc_depth;
        options.fit_to_pages = candidate.fit_to_pages;
        options.code_line_numbers = candidate.code_line_numbers;
        options.metadata_epoch_seconds = candidate.metadata_epoch_seconds;
        options.running = candidate.running;
    }
}

pub(super) fn set_baseline_grid(options: &mut WasmRenderOptions, points: f64) -> Result<()> {
    let grid = if points == 0.0 {
        None
    } else {
        Some(crate::BaselineGrid::from_points(points)?)
    };
    grid_fit(grid, options.fit_to_pages)?;
    options.theme.page.baseline_grid = grid;
    Ok(())
}

fn grid_fit(grid: Option<crate::BaselineGrid>, fit: Option<usize>) -> Result<()> {
    if grid.is_some() && fit.is_some_and(|pages| pages > 0) {
        return Err(invalid(
            "pdf_baseline_grid_incompatible: baseline grids cannot be combined with fit_to_pages; remove the page-fit target or disable the grid",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "browser_render_options_tests.rs"]
mod tests;
