//! Directional sessions reuse the same source/resource publication transactions.

use super::{FlowAssetReuse, FlowSession, FlowSessionError, FlowUpdate};
use crate::dep_invalidation::{FlowEdit, FlowEditBatchError};
use crate::display::DisplayList;
use crate::flow_display::{
    AssetResult, FlowDisplayLimits, FlowInlineStyle, FlowLayoutError, FlowLayoutOptions,
    FlowShapingContext, FlowTextRole, ResumableFlowDisplay,
};
use crate::span::SourceSpan;
use crate::text::{Direction, OwnedTextRun};
use std::ops::Deref;

/// Transactional editor session with an immutable paragraph base direction and
/// an explicitly directed host shaper. Supported repertoire and composition
/// limits are those of `ResumableFlowDisplay::to_bidirectional_display_list`.
///
/// Every source edit, resize, asset completion and highlighting change uses the
/// same directional profile. Failed operations retain the complete previous
/// source, display, assets and revision. The host supplies its shaper on each
/// operation and owns any callback side effects or font/resource changes.
///
/// Immutable `FlowSession` queries are available through `Deref`. Mutable
/// access to the inner session is intentionally absent so an ordinary shaping
/// callback cannot accidentally replace a directional display.
#[derive(Debug)]
pub struct BidirectionalFlowSession {
    session: FlowSession,
    direction: Direction,
}

impl Deref for BidirectionalFlowSession {
    type Target = FlowSession;
    fn deref(&self) -> &Self::Target {
        &self.session
    }
}

impl BidirectionalFlowSession {
    pub fn new<F>(
        source: &str,
        batch_size: usize,
        limits: FlowDisplayLimits,
        options: FlowLayoutOptions,
        direction: Direction,
        shape: F,
    ) -> Result<Self, FlowSessionError>
    where
        F: FnMut(
            &str,
            f32,
            FlowTextRole,
            FlowInlineStyle,
            FlowShapingContext,
        ) -> Result<OwnedTextRun, String>,
    {
        Self::new_with_source_options(
            source, batch_size, limits, options, None, false, direction, shape,
        )
    }

    /// Preserve grammar and source-aware punctuation through every transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_source_options<F>(
        source: &str,
        batch_size: usize,
        limits: FlowDisplayLimits,
        options: FlowLayoutOptions,
        profile: Option<crate::Profile>,
        smart_punctuation: bool,
        direction: Direction,
        shape: F,
    ) -> Result<Self, FlowSessionError>
    where
        F: FnMut(
            &str,
            f32,
            FlowTextRole,
            FlowInlineStyle,
            FlowShapingContext,
        ) -> Result<OwnedTextRun, String>,
    {
        let session = FlowSession::new_rendered(
            source,
            batch_size,
            limits,
            options,
            profile,
            smart_punctuation,
            &mut renderer(direction, shape),
        )?;
        Ok(Self { session, direction })
    }

    #[must_use]
    pub const fn base_direction(&self) -> Direction {
        self.direction
    }

    pub fn edit<F>(
        &mut self,
        expected_revision: u64,
        span: SourceSpan,
        replacement: &str,
        reuse: FlowAssetReuse,
        shape: F,
    ) -> Result<FlowUpdate, FlowSessionError>
    where
        F: FnMut(
            &str,
            f32,
            FlowTextRole,
            FlowInlineStyle,
            FlowShapingContext,
        ) -> Result<OwnedTextRun, String>,
    {
        self.session.edit_rendered(
            expected_revision,
            span,
            replacement,
            reuse,
            &mut renderer(self.direction, shape),
        )
    }

    pub fn replace_source<F>(
        &mut self,
        expected_revision: u64,
        source: &str,
        reuse: FlowAssetReuse,
        shape: F,
    ) -> Result<FlowUpdate, FlowSessionError>
    where
        F: FnMut(
            &str,
            f32,
            FlowTextRole,
            FlowInlineStyle,
            FlowShapingContext,
        ) -> Result<OwnedTextRun, String>,
    {
        self.session.replace_source_rendered(
            expected_revision,
            source,
            reuse,
            &mut renderer(self.direction, shape),
        )
    }

    pub fn edit_many<F>(
        &mut self,
        expected_revision: u64,
        edits: &[FlowEdit<'_>],
        reuse: FlowAssetReuse,
        shape: F,
    ) -> Result<FlowUpdate, FlowEditBatchError>
    where
        F: FnMut(
            &str,
            f32,
            FlowTextRole,
            FlowInlineStyle,
            FlowShapingContext,
        ) -> Result<OwnedTextRun, String>,
    {
        self.session.edit_many_rendered(
            expected_revision,
            edits,
            reuse,
            &mut renderer(self.direction, shape),
        )
    }

    pub fn reflow<F>(
        &mut self,
        options: FlowLayoutOptions,
        shape: F,
    ) -> Result<(), FlowSessionError>
    where
        F: FnMut(
            &str,
            f32,
            FlowTextRole,
            FlowInlineStyle,
            FlowShapingContext,
        ) -> Result<OwnedTextRun, String>,
    {
        self.session
            .reflow_rendered(options, &mut renderer(self.direction, shape))
    }

    pub fn provide_asset<F>(
        &mut self,
        result: AssetResult,
        shape: F,
    ) -> Result<(), FlowSessionError>
    where
        F: FnMut(
            &str,
            f32,
            FlowTextRole,
            FlowInlineStyle,
            FlowShapingContext,
        ) -> Result<OwnedTextRun, String>,
    {
        self.provide_assets(vec![result], shape)
    }

    pub fn provide_assets<F>(
        &mut self,
        results: Vec<AssetResult>,
        shape: F,
    ) -> Result<(), FlowSessionError>
    where
        F: FnMut(
            &str,
            f32,
            FlowTextRole,
            FlowInlineStyle,
            FlowShapingContext,
        ) -> Result<OwnedTextRun, String>,
    {
        self.session
            .provide_assets_rendered(results, &mut renderer(self.direction, shape))
    }

    pub fn reload_assets<F>(
        &mut self,
        expected_revision: u64,
        shape: F,
    ) -> Result<(), FlowSessionError>
    where
        F: FnMut(
            &str,
            f32,
            FlowTextRole,
            FlowInlineStyle,
            FlowShapingContext,
        ) -> Result<OwnedTextRun, String>,
    {
        self.session
            .reload_assets_rendered(expected_revision, &mut renderer(self.direction, shape))
    }

    pub fn set_code_highlighting<F>(
        &mut self,
        enabled: bool,
        shape: F,
    ) -> Result<(), FlowSessionError>
    where
        F: FnMut(
            &str,
            f32,
            FlowTextRole,
            FlowInlineStyle,
            FlowShapingContext,
        ) -> Result<OwnedTextRun, String>,
    {
        self.session
            .set_highlighting_rendered(enabled, &mut renderer(self.direction, shape))
    }
}

fn renderer<F>(
    direction: Direction,
    mut shape: F,
) -> impl FnMut(&ResumableFlowDisplay, FlowLayoutOptions, bool) -> Result<DisplayList, FlowLayoutError>
where
    F: FnMut(
        &str,
        f32,
        FlowTextRole,
        FlowInlineStyle,
        FlowShapingContext,
    ) -> Result<OwnedTextRun, String>,
{
    move |engine, options, highlighted| {
        if highlighted {
            engine.to_bidirectional_highlighted_display_list(options, direction, &mut shape)
        } else {
            engine.to_bidirectional_display_list(options, direction, &mut shape)
        }
    }
}
