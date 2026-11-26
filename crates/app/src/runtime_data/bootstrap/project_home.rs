//! Project-home Runtime adapters. Each section retains its own read result so partial data is
//! represented honestly instead of turning a failed query into an empty section.

use super::{
    ProjectLoadError, ProjectRecoveryIssue, ProjectRootRecoveryOutcome, RuntimeProjectData,
};
use hull_core::{
    ProjectCompletedWorkItem, ProjectId, ProjectTaskTitleCursor, ProjectTaskTitlePage,
    SeatViewSnapshot, WorkEvidenceArtifactSelection, WorkOutcomeCursor, WorkOutcomePage,
};
use hull_core::{ProjectLeadDesignation, ProjectMissionSnapshot, ProjectRoster};
use hull_runtime::ProjectActiveWorkSnapshot;
use hull_runtime::{DecisionReadContext, ProjectHomeSnapshot, Runtime};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct ProjectHomeLoadOutcome {
    pub selection: super::ProjectSelection,
    pub roster: Result<ProjectRoster, ProjectLoadError>,
    pub seat_view: Result<SeatViewSnapshot, ProjectLoadError>,
    pub mission_tree: Result<ProjectMissionSnapshot, ProjectLoadError>,
    pub active_work: Result<ProjectActiveWorkSnapshot, ProjectLoadError>,
    pub completed_work: Result<Vec<ProjectCompletedWorkItem>, ProjectLoadError>,
    pub lead_designation: Result<ProjectLeadDesignation, ProjectLoadError>,
    pub needs_you: Result<usize, ProjectLoadError>,
    pub folder_issue: Option<ProjectRecoveryIssue>,
    /// False when the Store root or filesystem health could not be conclusively observed.
    pub folder_health_confirmed: bool,
    pub recovery_issue: Option<ProjectRecoveryIssue>,
    pub mcp_failures: Option<Vec<hull_runtime::McpServerFailure>>,
}

impl RuntimeProjectData {
    pub async fn accept_completed_work(
        &self,
        task: hull_core::TaskId,
    ) -> Result<(), ProjectLoadError> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .accept_task(task, hull_core::Actor::User)
                    .await
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(super::map_join_error)?
    }

    pub async fn completed_work_page(
        &self,
        offset: usize,
    ) -> Result<Vec<ProjectCompletedWorkItem>, ProjectLoadError> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .project_completed_work(
                        project,
                        hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE + 1,
                        offset,
                    )
                    .await
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(super::map_join_error)?
    }

    /// Reads one authorized task-title page for explicit Project Home detail requests.
    pub async fn project_task_title_page(
        &self,
        task: hull_core::TaskId,
        cursor: Option<ProjectTaskTitleCursor>,
    ) -> Result<ProjectTaskTitlePage, ProjectLoadError> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(vec![project])
                    .map_err(ProjectLoadError::from)?;
                runtime
                    .project_task_title_page_for_user(&context, project, task, cursor)
                    .await
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(super::map_join_error)?
    }

    /// Reads one authorized work-outcome page for explicit result-detail requests.
    pub async fn work_outcome_page(
        &self,
        task: hull_core::TaskId,
        cursor: Option<WorkOutcomeCursor>,
    ) -> Result<Option<WorkOutcomePage>, ProjectLoadError> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(vec![project])
                    .map_err(ProjectLoadError::from)?;
                runtime
                    .work_outcome_page_for_user(&context, project, task, cursor)
                    .await
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(super::map_join_error)?
    }

    /// Reads one authenticated page of a specific completed-work evidence artifact.
    pub async fn work_evidence_text(
        &self,
        selection: WorkEvidenceArtifactSelection,
    ) -> Result<(Option<String>, String), ProjectLoadError> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(vec![project])
                    .map_err(ProjectLoadError::from)?;
                runtime
                    .work_evidence_text_for_user(&context, selection)
                    .await
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(super::map_join_error)?
    }

    /// Loads metadata, seat usage/status, and actionable decisions independently through the
    /// existing Runtime facade. Each source preserves its own failure state for partial rendering.
    pub async fn load_project_home(
        &self,
        selection: super::ProjectSelection,
    ) -> ProjectHomeLoadOutcome {
        let Some(guard) = self.tracker.begin_when_available().await else {
            return ProjectHomeLoadOutcome::stopped(selection);
        };
        let runtime = self.runtime.clone();
        let project_contexts = self.project_contexts.clone();
        let project = selection.project();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            let cached_issue = project_contexts.recovery_issue(project).await;
            load_project_home_sources(runtime, selection, project, cached_issue).await
        });
        tokio_util::task::AbortOnDropHandle::new(task)
            .await
            .unwrap_or_else(|error| {
                ProjectHomeLoadOutcome::task_failed(selection, std::sync::Arc::new(error))
            })
    }

    pub async fn load_mission_usage(
        &self,
        mission: hull_core::MissionId,
    ) -> Result<hull_core::UsageTotals, ProjectLoadError> {
        let guard = self
            .tracker
            .begin_when_available()
            .await
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                let totals = runtime
                    .usage_totals(project, hull_core::UsageBy::Mission)
                    .await
                    .map_err(ProjectLoadError::from)?;
                let subject = hull_core::UsageSubject::Mission(mission);
                Ok(totals
                    .into_iter()
                    .find(|totals| totals.subject == subject)
                    .unwrap_or(hull_core::UsageTotals::empty(subject)))
            })
            .await
            .map_err(super::map_join_error)?
    }

    pub async fn retry_project_root_recovery(&self) -> ProjectRootRecoveryOutcome {
        let Some(guard) = self.tracker.begin_operation() else {
            return ProjectRootRecoveryOutcome::CouldNotCheck;
        };
        let project_contexts = self.project_contexts.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                project_contexts.retry_project_root_recovery(project).await
            })
            .await
            .unwrap_or(ProjectRootRecoveryOutcome::CouldNotCheck)
    }
}

async fn observed_project_root_issue(
    roster: &ProjectRoster,
) -> (Option<ProjectRecoveryIssue>, bool) {
    match super::project_contexts::canonical_project_root(roster.project.root.clone()).await {
        Ok(_) => (None, true),
        Err(super::project_contexts::RootHealth::Missing) => {
            (Some(ProjectRecoveryIssue::MissingRoot), true)
        }
        Err(super::project_contexts::RootHealth::Unavailable) => {
            (Some(ProjectRecoveryIssue::RootUnavailable), true)
        }
        Err(super::project_contexts::RootHealth::Unknown) => (None, false),
    }
}

async fn project_is_archived(runtime: &Runtime, project: ProjectId) -> Option<bool> {
    // ProjectRoster omits archive metadata. Consult the user-visible project list only when a
    // recovery issue exists, so healthy Project Home loads do not pay for another query.
    let mut offset = 0;
    loop {
        let page = runtime.list_projects(offset, 500).await.ok()?;
        if let Some(item) = page.projects.iter().find(|item| item.id == project) {
            return Some(item.archived_at.is_some());
        }
        match page.next_offset {
            Some(next) if next > offset => offset = next,
            _ => return None,
        }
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
    } = runtime
        .project_home_snapshot(project, super::PROJECT_SEAT_LIMIT)
        .await;
    let (folder_issue, folder_health_confirmed) = match &roster {
        Ok(roster) if roster.project.id == project => observed_project_root_issue(roster).await,
        _ => (None, false),
    };
    let archived = (folder_issue.is_some() || cached_issue.is_some())
        && project_is_archived(&runtime, project).await == Some(true);
    let folder_issue = (!archived).then_some(folder_issue).flatten();
    // Only Runtime's context/reconciliation state proves wake admission is paused. A filesystem
    // observation is useful to show, but is not itself evidence that scheduler recovery ran.
    let recovery_issue = (!archived).then_some(cached_issue).flatten();
    ProjectHomeLoadOutcome {
        selection,
        roster: roster.map_err(ProjectLoadError::from),
        seat_view: seat_view.map_err(ProjectLoadError::from),
        mission_tree: mission_tree.map_err(ProjectLoadError::from),
        active_work: active_work.map_err(ProjectLoadError::from),
        completed_work: completed_work.map_err(ProjectLoadError::from),
        lead_designation: lead_designation.map_err(ProjectLoadError::from),
        needs_you: needs_you.map_err(ProjectLoadError::from),
        folder_issue,
        folder_health_confirmed,
        recovery_issue,
        mcp_failures: runtime
            .project_mcp_failures(project)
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
            folder_issue: None,
            folder_health_confirmed: false,
            recovery_issue: None,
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
            folder_issue: None,
            folder_health_confirmed: false,
            recovery_issue: None,
            mcp_failures: None,
        }
    }
}

#[cfg(test)]
mod tests;
