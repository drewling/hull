//! Project-home Runtime adapters. Each section retains its own read result so partial data is
//! represented honestly instead of turning a failed query into an empty section.

use super::{
    ProjectLoadError, ProjectRecoveryIssue, ProjectRootRecoveryOutcome, RuntimeProjectData,
};
use hull_core::{
    ProjectId, SeatViewSnapshot, WorkEvidenceArtifactSelection, WorkOutcomeCursor, WorkOutcomePage,
};
use hull_core::{ProjectLeadDesignation, ProjectMissionSnapshot, ProjectRoster};
use hull_runtime::ProjectActiveWorkSnapshot;
use hull_runtime::{ProjectCompletedWorkPage, ProjectHomeSnapshot, Runtime};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone)]
pub(crate) struct ProjectHomeLoadOutcome {
    pub selection: super::ProjectSelection,
    pub roster: Result<ProjectRoster, ProjectLoadError>,
    pub seat_view: Result<SeatViewSnapshot, ProjectLoadError>,
    pub mission_tree: Result<ProjectMissionSnapshot, ProjectLoadError>,
    pub active_work: Result<ProjectActiveWorkSnapshot, ProjectLoadError>,
    pub completed_work: Result<ProjectCompletedWorkPage, ProjectLoadError>,
    pub lead_designation: Result<ProjectLeadDesignation, ProjectLoadError>,
    pub needs_you: Result<Vec<hull_core::DecisionSnapshot>, ProjectLoadError>,
    pub archived: Option<bool>,
    pub folder_issue: Option<ProjectRecoveryIssue>,
    /// False when the Store root or filesystem health could not be conclusively observed.
    pub folder_health_confirmed: bool,
    pub recovery_issue: Option<ProjectRecoveryIssue>,
    pub team_file_rejected: Option<bool>,
    pub mcp_failures: Option<Vec<hull_runtime::McpServerFailure>>,
}

impl RuntimeProjectData {
    pub async fn accept_completed_work(
        &self,
        task: hull_core::TaskId,
    ) -> Result<(), ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime.accept_task(task, hull_core::Actor::User).await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn completed_work_page(
        &self,
        scope: hull_core::Scope,
        offset: usize,
        cleared: hull_core::ClearedResults,
    ) -> Result<ProjectCompletedWorkPage, ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime
                    .visible_completed_work_page(scope, offset, cleared)
                    .await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn dismiss_delivered_through(
        &self,
        through: hull_core::Timestamp,
    ) -> Result<std::collections::HashSet<hull_core::WorkDismissalIdentity>, ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime.dismiss_delivered_through(project, through).await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn set_delivered_dismissals(
        &self,
        dismissals: std::collections::HashSet<hull_core::WorkDismissalIdentity>,
        dismissed: bool,
    ) -> Result<(), ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime
                    .set_work_dismissal_identities(
                        Some(project),
                        dismissals,
                        hull_core::WorkDismissalKind::Delivered,
                        dismissed,
                    )
                    .await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn delivered_dismissals(
        &self,
    ) -> Result<std::collections::HashSet<hull_core::WorkDismissalIdentity>, ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.tracker
            .run_read(&self.executor, async move {
                runtime
                    .work_dismissals(Some(project), hull_core::WorkDismissalKind::Delivered)
                    .await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn set_delivered_dismissal(
        &self,
        task: hull_core::TaskId,
        revision: u64,
        dismissed: bool,
    ) -> Result<(), ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime
                    .set_work_dismissal(
                        Some(project),
                        task.to_string(),
                        revision,
                        hull_core::WorkDismissalKind::Delivered,
                        dismissed,
                    )
                    .await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    /// Reads one authorized task's complete title for explicit Project Home detail requests.
    pub async fn project_task_title(
        &self,
        task: hull_core::TaskId,
    ) -> Result<String, ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime.project_task_title(project, task).await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    /// Reads one authorized work-outcome page for explicit result-detail requests.
    pub async fn work_outcome_page(
        &self,
        task: hull_core::TaskId,
        cursor: Option<WorkOutcomeCursor>,
    ) -> Result<Option<WorkOutcomePage>, ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime.work_outcome_page(project, task, cursor).await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn work_evidence_file(
        &self,
        selection: WorkEvidenceArtifactSelection,
    ) -> Result<(PathBuf, hull_core::ArtifactRef, Vec<u8>), ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime.work_evidence_file(project, selection).await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn load_project_metadata(
        &self,
    ) -> Result<hull_core::ProjectRecord, ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        let roster = self
            .tracker
            .run_read(&self.executor, async move {
                runtime
                    .project_roster(project, super::PROJECT_SEAT_LIMIT)
                    .await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)?;
        if roster.project.id != project {
            return Err(ProjectLoadError::Busy);
        }
        Ok(roster.project)
    }

    pub async fn load_project_home_seats(
        &self,
    ) -> Result<(SeatViewSnapshot, ProjectRoster), ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        let (snapshot, roster) = self
            .tracker
            .run_read(&self.executor, async move {
                let snapshot = runtime
                    .seat_view_snapshot(project, super::PROJECT_SEAT_LIMIT)
                    .await?;
                let roster = runtime
                    .project_roster(project, super::PROJECT_SEAT_LIMIT)
                    .await?;
                Ok::<_, hull_runtime::RuntimeError>((snapshot, roster))
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)?;
        if snapshot.project != project
            || roster.project.id != project
            || snapshot.seats.iter().any(|seat| seat.project != project)
        {
            return Err(ProjectLoadError::Busy);
        }
        Ok((snapshot, roster))
    }

    pub async fn load_project_mission_tree(
        &self,
    ) -> Result<ProjectMissionSnapshot, ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        let snapshot = self
            .tracker
            .run_read(&self.executor, async move {
                runtime.project_mission_snapshot(project).await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)?;
        if snapshot.project != project {
            return Err(ProjectLoadError::Busy);
        }
        Ok(snapshot)
    }

    /// Loads metadata, seat usage/status, and actionable decisions independently through the
    /// existing Runtime facade. Each source preserves its own failure state for partial rendering.
    pub async fn load_project_home(
        &self,
        selection: super::ProjectSelection,
    ) -> ProjectHomeLoadOutcome {
        let runtime = self.runtime.clone();
        let project_contexts = self.project_contexts.clone();
        let project = selection.project();
        match self
            .tracker
            .run_read(&self.executor, async move {
                let cached_issue = project_contexts.recovery_issue(project).await;
                load_project_home_sources(runtime, selection, project, cached_issue).await
            })
            .await
        {
            Ok(outcome) => outcome,
            Err(hull_runtime::ReadExecutionError::TaskFailed(error)) => {
                ProjectHomeLoadOutcome::task_failed(selection, Arc::new(error))
            }
            Err(
                hull_runtime::ReadExecutionError::Closed | hull_runtime::ReadExecutionError::Busy,
            ) => ProjectHomeLoadOutcome::stopped(selection),
        }
    }

    pub async fn load_mission_usage(
        &self,
        mission: hull_core::MissionId,
    ) -> Result<hull_core::UsageTotals, ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.tracker
            .wait_and_drain(&self.executor, async move {
                runtime
                    .mission_usage_totals(project, mission)
                    .await
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(ProjectLoadError::from)?
    }

    pub async fn locate_project_root(&self, folder: PathBuf) -> ProjectRootRecoveryOutcome {
        let project_contexts = self.project_contexts.clone();
        let project = self.project;
        self.tracker
            .drain_operation(&self.executor, async move {
                project_contexts.locate_project_root(project, folder).await
            })
            .await
            .unwrap_or(ProjectRootRecoveryOutcome::CouldNotCheck)
    }

    pub async fn retry_project_root_recovery(&self) -> ProjectRootRecoveryOutcome {
        let project_contexts = self.project_contexts.clone();
        let project = self.project;
        self.tracker
            .drain_operation(&self.executor, async move {
                project_contexts.retry_project_root_recovery(project).await
            })
            .await
            .unwrap_or(ProjectRootRecoveryOutcome::CouldNotCheck)
    }
}

async fn load_project_home_sources(
    runtime: Runtime,
    selection: super::ProjectSelection,
    project: ProjectId,
    cached_issue: Option<ProjectRecoveryIssue>,
) -> ProjectHomeLoadOutcome {
    let ProjectHomeSnapshot {
        seat_view,
        roster,
        mission_tree,
        active_work,
        completed_work,
        lead_designation,
        needs_you,
        archived,
        folder_health,
        suppress_folder_issues,
        team_file_rejected,
        mcp_failures,
    } = runtime
        .project_home_snapshot(project, super::PROJECT_SEAT_LIMIT, cached_issue.is_some())
        .await;
    let (folder_issue, folder_health_confirmed) = match folder_health {
        Ok(()) => (None, true),
        Err(hull_runtime::RootHealth::Missing) => (Some(ProjectRecoveryIssue::MissingRoot), true),
        Err(hull_runtime::RootHealth::Unavailable) => {
            (Some(ProjectRecoveryIssue::RootUnavailable), true)
        }
        Err(hull_runtime::RootHealth::Unknown) => (None, false),
    };
    let folder_issue = (!suppress_folder_issues).then_some(folder_issue).flatten();
    // Only Runtime's context/reconciliation state proves wake admission is paused. A filesystem
    // observation is useful to show, but is not itself evidence that scheduler recovery ran.
    let recovery_issue = (!suppress_folder_issues).then_some(cached_issue).flatten();
    ProjectHomeLoadOutcome {
        selection,
        roster: roster.map_err(ProjectLoadError::from),
        seat_view: seat_view.map_err(ProjectLoadError::from),
        mission_tree: mission_tree.map_err(ProjectLoadError::from),
        active_work: active_work.map_err(ProjectLoadError::from),
        completed_work: completed_work.map_err(ProjectLoadError::from),
        lead_designation: lead_designation.map_err(ProjectLoadError::from),
        needs_you: needs_you.map_err(ProjectLoadError::from),
        archived: archived
            .inspect_err(|error| tracing::warn!(%error, "project archive status unavailable"))
            .ok(),
        folder_issue,
        folder_health_confirmed,
        recovery_issue,
        team_file_rejected,
        mcp_failures: mcp_failures
            .inspect_err(|error| tracing::warn!(%error, "project MCP status unavailable"))
            .ok(),
    }
}

impl ProjectHomeLoadOutcome {
    fn stopped(selection: super::ProjectSelection) -> Self {
        Self {
            selection,
            roster: Err(ProjectLoadError::ExecutorStopped),
            seat_view: Err(ProjectLoadError::ExecutorStopped),
            mission_tree: Err(ProjectLoadError::ExecutorStopped),
            active_work: Err(ProjectLoadError::ExecutorStopped),
            completed_work: Err(ProjectLoadError::ExecutorStopped),
            lead_designation: Err(ProjectLoadError::ExecutorStopped),
            needs_you: Err(ProjectLoadError::ExecutorStopped),
            archived: None,
            folder_issue: None,
            folder_health_confirmed: false,
            recovery_issue: None,
            team_file_rejected: None,
            mcp_failures: None,
        }
    }

    fn task_failed(selection: super::ProjectSelection, error: Arc<tokio::task::JoinError>) -> Self {
        Self {
            selection,
            roster: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            seat_view: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            mission_tree: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            active_work: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            completed_work: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            lead_designation: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            needs_you: Err(ProjectLoadError::TaskFailed(error)),
            archived: None,
            folder_issue: None,
            folder_health_confirmed: false,
            recovery_issue: None,
            team_file_rejected: None,
            mcp_failures: None,
        }
    }
}
