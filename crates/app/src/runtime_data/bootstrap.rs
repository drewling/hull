//! App-facing, read-only projection of real Runtime project state.
//!
//! This module deliberately accepts an already-constructed Runtime and a selected ProjectId.
//! Project discovery and Runtime construction remain with the app bootstrap owner until the app
//! owns a durable project registry and its Store dependency.

use hull_core::{CommandId, ProjectId, SeatViewSnapshot};
use hull_runtime::{Runtime, RuntimeError};

/// Bound for the complete project roster requested by the initial workbench.
pub const PROJECT_SEAT_LIMIT: usize = 500;

/// Window-local selection identity used to reject results from an earlier project selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectSelection {
    project: ProjectId,
    request_id: CommandId,
}

impl ProjectSelection {
    #[must_use]
    pub const fn project(self) -> ProjectId {
        self.project
    }

    #[must_use]
    pub const fn request_id(self) -> CommandId {
        self.request_id
    }
}

/// Tracks project selection changes independently of durable project state.
#[derive(Default)]
pub struct ProjectSelectionEpoch {
    current: Option<ProjectSelection>,
}

impl ProjectSelectionEpoch {
    /// Starts a new selection epoch, even when selecting the same project again.
    pub fn select(&mut self, project: ProjectId) -> ProjectSelection {
        let selection = ProjectSelection {
            project,
            request_id: CommandId::new(),
        };
        self.current = Some(selection);
        selection
    }

    #[must_use]
    pub fn is_current(&self, selection: ProjectSelection) -> bool {
        self.current == Some(selection)
    }
}

/// Real Runtime-backed source for the native app's project view.
#[derive(Clone)]
pub struct RuntimeProjectData {
    runtime: Runtime,
}

impl RuntimeProjectData {
    #[must_use]
    pub fn new(runtime: Runtime) -> Self {
        Self { runtime }
    }

    /// Reads the complete bounded project seat snapshot without waking or mutating seats.
    ///
    /// The caller must poll this future on a Tokio runtime. GPUI's background executor is not a
    /// Tokio runtime, so the app bridge must dispatch the read onto its owned Tokio runtime and
    /// return the tagged outcome to GPUI before rendering.
    ///
    /// The request token is retained for both success and failure so callers can apply the
    /// current-selection check before rendering either outcome. A missing project, oversized
    /// roster, or Runtime failure is returned as an error so the UI can render its real load-error
    /// state instead of fixture data.
    pub async fn load_project(&self, selection: ProjectSelection) -> ProjectLoadOutcome {
        let result = self
            .runtime
            .seat_view_snapshot(selection.project(), PROJECT_SEAT_LIMIT)
            .await;
        ProjectLoadOutcome { selection, result }
    }
}

/// Result of a Runtime read, tagged with the request identity that produced it.
pub struct ProjectLoadOutcome {
    pub selection: ProjectSelection,
    pub result: Result<SeatViewSnapshot, RuntimeError>,
}

#[cfg(test)]
mod tests {
    use super::{ProjectLoadOutcome, ProjectSelectionEpoch};
    use hull_core::ProjectId;
    use hull_runtime::RuntimeError;

    #[test]
    fn failed_reads_keep_the_selection_token_for_staleness_checks() {
        let mut selections = ProjectSelectionEpoch::default();
        let selection = selections.select(ProjectId::new());
        let failed = ProjectLoadOutcome {
            selection,
            result: Err(RuntimeError::ShuttingDown),
        };

        assert_eq!(failed.selection, selection);
        assert!(failed.result.is_err());
    }

    #[test]
    fn old_project_reads_are_stale_after_switch_and_reselect() {
        let mut selections = ProjectSelectionEpoch::default();
        let project = ProjectId::new();
        let first = selections.select(project);
        let other = selections.select(ProjectId::new());
        let second = selections.select(project);

        assert!(!selections.is_current(first));
        assert!(!selections.is_current(other));
        assert!(selections.is_current(second));
    }
}
