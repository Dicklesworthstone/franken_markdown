//! Explicit admission results for the dependency-free diagram compiler.

use std::cell::Cell;
use std::fmt;

/// The implementation that produced a compiled diagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagramRenderer {
    /// The bounded compiler included in `franken_markdown`.
    InTree,
}

impl DiagramRenderer {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InTree => "franken_markdown",
        }
    }
}

/// Why a caller's preferred provider did not produce a diagram.
///
/// The engine does not contact or instantiate a provider. A host may pass its
/// actual result to [`super::render_diagram_fallback`]. Only `Unavailable` and
/// `Unsupported` permit another compiler to run. Security, resource, and input
/// refusals remain refusals, even when the in-tree grammar accepts the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagramProviderFailure {
    Unavailable,
    Unsupported,
    Malformed,
    Unauthorized,
    BudgetExceeded,
}

impl DiagramProviderFailure {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unavailable => "provider_unavailable",
            Self::Unsupported => "provider_unsupported",
            Self::Malformed => "provider_malformed",
            Self::Unauthorized => "provider_unauthorized",
            Self::BudgetExceeded => "provider_budget_exceeded",
        }
    }
}

/// Classification of a whole-diagram refusal. No partial SVG is returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagramErrorKind {
    Unsupported,
    Malformed,
    BudgetExceeded,
    Unauthorized,
    Geometry,
    /// A legacy family refused the source without a finer diagnosis. This
    /// conservative category must never be interpreted as permission to retry
    /// with a more permissive renderer.
    Unclassified,
}

/// A stable reason for keeping the exact source instead of drawing a diagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiagramError {
    pub kind: DiagramErrorKind,
    pub message: &'static str,
}

impl DiagramError {
    pub(super) const fn new(kind: DiagramErrorKind, message: &'static str) -> Self {
        Self { kind, message }
    }

    #[must_use]
    pub const fn code(self) -> &'static str {
        match self.kind {
            DiagramErrorKind::Unsupported => "diagram_unsupported",
            DiagramErrorKind::Malformed => "diagram_malformed",
            DiagramErrorKind::BudgetExceeded => "diagram_budget_exceeded",
            DiagramErrorKind::Unauthorized => "diagram_unauthorized",
            DiagramErrorKind::Geometry => "diagram_geometry",
            DiagramErrorKind::Unclassified => "diagram_refused",
        }
    }
}

impl fmt::Display for DiagramError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for DiagramError {}

/// Retains a precise refusal while the existing bounded parser uses `Option`
/// for ordinary syntax failures. The cell is local to one compilation, shared
/// only by its cursors. The first refusal always wins.
#[derive(Default)]
pub(super) struct Admission(Cell<Option<DiagramError>>);

impl Admission {
    pub fn refuse<T>(&self, kind: DiagramErrorKind, message: &'static str) -> Option<T> {
        if self.0.get().is_none() {
            self.0.set(Some(DiagramError::new(kind, message)));
        }
        None
    }

    pub fn limit<T>(&self, message: &'static str) -> Option<T> {
        self.refuse(DiagramErrorKind::BudgetExceeded, message)
    }

    pub fn unsupported<T>(&self, message: &'static str) -> Option<T> {
        self.refuse(DiagramErrorKind::Unsupported, message)
    }

    pub fn finish<T>(&self, value: Option<T>, malformed: &'static str) -> Result<T, DiagramError> {
        value.ok_or_else(|| {
            self.0
                .get()
                .unwrap_or_else(|| DiagramError::new(DiagramErrorKind::Malformed, malformed))
        })
    }
}

pub(super) fn validate_source(source: &str, language: &str) -> Result<(), DiagramError> {
    if source.len() > 64 * 1024 {
        return Err(DiagramError::new(
            DiagramErrorKind::BudgetExceeded,
            "diagram exceeds the 64 KiB source limit",
        ));
    }
    if language.len() > 128 {
        return Err(DiagramError::new(
            DiagramErrorKind::BudgetExceeded,
            "diagram language exceeds the 128 byte limit",
        ));
    }
    if source.chars().any(|ch| {
        (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
            || matches!(ch, '\u{fffe}' | '\u{ffff}')
    }) {
        return Err(DiagramError::new(
            DiagramErrorKind::Malformed,
            "diagram contains an invalid control or noncharacter",
        ));
    }
    Ok(())
}
