//! Project-home Runtime adapters. Each section retains its own read result so partial data is
//! represented honestly instead of turning a failed query into an empty section.

use super::{
    ProjectLoadError, ProjectRecoveryIssue, ProjectRootRecoveryOutcome, RuntimeProjectData,
};
use hull_core::{
    ProjectCompletedWorkItem, ProjectId, ProjectTaskTitleCursor, ProjectTaskTitlePage,
    SeatViewSnapshot, WorkEvidenceArtifactCursor, WorkEvidenceArtifactSelection, WorkOutcomeCursor,
    WorkOutcomePage,
};
use hull_core::{ProjectLeadDesignation, ProjectMissionSnapshot, ProjectRoster};
use hull_runtime::ProjectActiveWorkSnapshot;
use hull_runtime::{DecisionInboxFilter, DecisionReadContext, Runtime};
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
    pub async fn work_evidence_artifact_page(
        &self,
        selection: WorkEvidenceArtifactSelection,
        cursor: Option<WorkEvidenceArtifactCursor>,
    ) -> Result<hull_runtime::WorkEvidenceArtifactRead, ProjectLoadError> {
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
                    .work_evidence_artifact_page_for_user(&context, selection, cursor)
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
        #[cfg(test)]
        {
            let gate = self
                .root_recovery_test_gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((started, release)) = gate {
                let _test_result = started.send(());
                let _test_result = release.await;
            }
        }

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

    pub async fn restore_default_project_lead(
        &self,
    ) -> Result<hull_runtime::ProjectLeadProvision, ProjectLoadError> {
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
                    .restore_default_project_lead(project)
                    .await
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(super::map_join_error)?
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
    // Read the cursor-bearing snapshot first. Every other section read is started only after this
    // barrier, so an event page cannot be acknowledged with metadata, decisions, or plans read
    // from before the page's committed state.
    let seat_view = runtime
        .seat_view_snapshot(project, super::PROJECT_SEAT_LIMIT)
        .await
        .map_err(Arc::new);
    let roster = runtime.project_roster(project, super::PROJECT_SEAT_LIMIT);
    let mission_tree = runtime.project_mission_snapshot(project);
    let needs_you = async {
        let context = DecisionReadContext::for_local_user(vec![project])?;
        let mut after = None;
        let mut count = 0usize;
        loop {
            let page = runtime
                .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, after, 100)
                .await?;
            count = count.saturating_add(page.decisions.len());
            after = page.next_after_id;
            if after.is_none() {
                break Ok::<usize, hull_runtime::RuntimeError>(count);
            }
        }
    };
    let active_work = async {
        match &seat_view {
            Ok(snapshot) => {
                runtime
                    .project_active_work_snapshot_with_seat_view(project, snapshot)
                    .await
            }
            Err(_) => runtime.project_active_work_snapshot(project).await,
        }
    };
    let completed_work = runtime.project_completed_work(
        project,
        hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE + 1,
        0,
    );
    let lead_designation = runtime.project_lead_designation(project);
    let (roster, mission_tree, active_work, completed_work, lead_designation, needs_you) = tokio::join!(
        roster,
        mission_tree,
        active_work,
        completed_work,
        lead_designation,
        needs_you
    );
    let roster = roster.map_err(Arc::new);
    let needs_you = needs_you.map_err(Arc::new);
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
        roster: roster.map_err(ProjectLoadError::Runtime),
        seat_view: seat_view.map_err(ProjectLoadError::Runtime),
        mission_tree: mission_tree.map_err(ProjectLoadError::from),
        active_work: active_work.map_err(ProjectLoadError::from),
        completed_work: completed_work.map_err(ProjectLoadError::from),
        lead_designation: lead_designation.map_err(ProjectLoadError::from),
        needs_you: needs_you.map_err(ProjectLoadError::Runtime),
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
mod tests {
    use super::super::tests::block_on_without_tokio;
    use super::super::{ProjectRootRecoveryOutcome, ProjectSelection};
    use hull_core::CommandId;
    use std::fs;
    use uuid::Uuid;

    #[test]
    fn project_home_inbox_count_includes_more_than_one_page() {
        use hull_core::{
            Actor, DecisionHopState, DecisionRevision, DecisionRouteHop, Scope, SeatId, Timestamp,
        };
        use hull_runtime::{AdvanceDecisionRouteInput, CreateDecisionInput};
        let (_root, store, runtime, executor, data) =
            super::super::test_support::decision_runtime_fixture();
        let project = data.project();
        let seat = SeatId::new();
        executor
            .block_on(runtime.create_seat(project, seat, "Requester".into(), "worker".into()))
            .unwrap();
        for _ in 0..101 {
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            snapshot.request.scope = hull_core::DecisionScope::Project(Scope::of_project(project));
            snapshot.request.origin.requester = seat;
            let now = Timestamp::now();
            snapshot.request.route = vec![
                DecisionRouteHop {
                    holder: Actor::Seat(seat),
                    entered_at: now,
                    state: DecisionHopState::Current,
                },
                DecisionRouteHop {
                    holder: Actor::User,
                    entered_at: now,
                    state: DecisionHopState::Waiting,
                },
            ];
            let decision = snapshot.request.id;
            store
                .create_decision(CreateDecisionInput {
                    actor: Actor::Seat(seat),
                    owner: seat,
                    request: snapshot.request,
                })
                .unwrap();
            store
                .advance_decision_route(AdvanceDecisionRouteInput {
                    command_id: CommandId::new(),
                    decision,
                    expected_revision: DecisionRevision::FIRST,
                    actor: Actor::Seat(seat),
                    owner: Some(seat),
                    user_override_reason: None,
                })
                .unwrap();
        }
        let selection = ProjectSelection::new(project, CommandId::new());
        assert_eq!(
            block_on_without_tokio(data.load_project_home(selection))
                .needs_you
                .unwrap(),
            101
        );
        drop(data);
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }

    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "Keeps the full root-recovery lifecycle in one end-to-end test."
    )]
    async fn project_home_retries_missing_and_unavailable_roots_before_recovery() {
        let temp = tempfile::tempdir().expect("fixture directory is created");
        let data_dir = temp.path().join("data");
        let secondary_root = temp.path().join("secondary-root");
        fs::create_dir_all(&data_dir).expect("data directory is created");
        fs::create_dir_all(&secondary_root).expect("secondary root is created");
        let mut host =
            super::super::test_support::start_test_host(data_dir).expect("runtime host starts");
        let data = super::super::test_support::create_host_project(&host);
        data.project_contexts
            .ensure(data.project())
            .await
            .expect("baseline project context opens");
        let secondary_project = hull_core::ProjectId::new();
        data.runtime
            .create_project(
                secondary_project,
                "Secondary".to_owned(),
                secondary_root.clone(),
            )
            .await
            .expect("secondary project is created");
        let moved_root = temp.path().join("moved-secondary");
        fs::rename(&secondary_root, &moved_root).expect("secondary root is moved");

        let secondary = data.host_data().for_project(secondary_project, "Secondary");
        let selection = ProjectSelection::new(secondary_project, CommandId::new());
        let outcome = secondary.load_project_home(selection).await;

        assert_eq!(
            outcome.folder_issue,
            Some(super::super::ProjectRecoveryIssue::MissingRoot)
        );
        assert_eq!(outcome.recovery_issue, None);
        let opened = data.project_contexts.opened().await;
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].project, data.project());
        assert!(
            !data
                .project_contexts
                .discover_due_projects()
                .await
                .contains(&secondary_project),
            "observing a missing root in Project Home does not claim scheduler admission is paused"
        );

        assert!(
            data.project_contexts
                .ensure(secondary_project)
                .await
                .is_err()
        );
        assert!(matches!(
            secondary.retry_project_root_recovery().await,
            ProjectRootRecoveryOutcome::StillMissing
        ));
        assert_eq!(
            data.project_contexts
                .recovery_issue(secondary_project)
                .await,
            Some(super::super::ProjectRecoveryIssue::MissingRoot)
        );
        fs::write(&secondary_root, "not a directory")
            .expect("a file at the registered root is unavailable as a project folder");
        assert!(matches!(
            secondary.retry_project_root_recovery().await,
            ProjectRootRecoveryOutcome::StillUnavailable
        ));
        assert_eq!(
            data.project_contexts
                .recovery_issue(secondary_project)
                .await,
            Some(super::super::ProjectRecoveryIssue::RootUnavailable)
        );
        fs::remove_file(&secondary_root).expect("the invalid root fixture is removed");
        fs::rename(&moved_root, &secondary_root).expect("original project root is restored");
        assert!(
            matches!(
                secondary.retry_project_root_recovery().await,
                ProjectRootRecoveryOutcome::Recovered
            ),
            "retry completes only after context opening and startup reconciliation"
        );
        let recovered_roster = data
            .runtime
            .project_roster(secondary_project, 1)
            .await
            .expect("the original project remains registered");
        let recovered_root = recovered_roster.project.root;
        assert_eq!(
            fs::canonicalize(recovered_root).expect("recovered root resolves"),
            fs::canonicalize(&secondary_root).expect("restored fixture root resolves")
        );
        assert!(
            !data
                .project_contexts
                .discover_due_projects()
                .await
                .contains(&secondary_project),
            "successful context opening and startup reconciliation clear the scheduler pause"
        );
        let reconciled = secondary
            .load_project_home(ProjectSelection::new(secondary_project, CommandId::new()))
            .await;
        assert_eq!(reconciled.recovery_issue, None);
        assert_eq!(reconciled.folder_issue, None);
        assert_eq!(data.project_contexts.opened().await.len(), 2);

        host.shutdown_and_join();
    }

    #[tokio::test]
    async fn project_home_keeps_archived_project_root_failure_unclassified() {
        let temp = tempfile::tempdir().expect("fixture directory is created");
        let data_dir = temp.path().join("data");
        let secondary_root = temp.path().join("secondary-root");
        fs::create_dir_all(&data_dir).expect("data directory is created");
        fs::create_dir_all(&secondary_root).expect("secondary root is created");
        let mut host =
            super::super::test_support::start_test_host(data_dir).expect("runtime host starts");
        let data = host.data();
        let secondary_project = hull_core::ProjectId::new();
        data.runtime
            .create_project(
                secondary_project,
                "Secondary".to_owned(),
                secondary_root.clone(),
            )
            .await
            .expect("secondary project is created");
        fs::remove_dir_all(&secondary_root).expect("secondary root is removed");
        data.runtime
            .archive_project(secondary_project, true)
            .await
            .expect("secondary project is archived");

        let secondary = data.for_project(secondary_project, "Secondary");
        let selection = ProjectSelection::new(secondary_project, CommandId::new());
        let outcome = secondary.load_project_home(selection).await;

        assert_eq!(outcome.folder_issue, None);
        assert_eq!(outcome.recovery_issue, None);
        host.shutdown_and_join();
    }

    #[test]
    fn project_home_adapter_reads_active_work_with_other_home_sections() {
        let root = std::env::temp_dir().join(format!("hull-project-home-{}", Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        let mut host =
            super::super::test_support::start_test_host(root.clone()).expect("runtime host starts");
        let data = super::super::test_support::create_host_project(&host);
        let selection = ProjectSelection::new(data.project(), CommandId::new());
        let entry = block_on_without_tokio(data.load_project(selection));
        assert_eq!(entry.selection, selection);
        assert!(
            entry.result.is_ok(),
            "project entry succeeds before Home loads"
        );
        let outcome = block_on_without_tokio(data.load_project_home(selection));
        assert_eq!(outcome.selection, selection);
        let roster = outcome.roster.expect("project metadata loads");
        assert_eq!(roster.project.id, data.project());
        assert_ne!(roster.project.name, "");
        assert!(matches!(roster.pods.as_slice(), []));
        let active_work = outcome.active_work.expect("active-work projection loads");
        assert_eq!(active_work.project, data.project());
        assert_eq!(active_work.items, Vec::new());
        assert!(!active_work.has_more);
        let missions = outcome.mission_tree.expect("project missions load");
        assert_eq!(missions.project, data.project());
        assert!(matches!(missions.missions.as_slice(), []));
        let seats = outcome.seat_view.unwrap().seats;
        assert_eq!(seats.len(), 1);
        assert_eq!(seats[0].display_name, "Lead");
        let original_lead = seats[0].seat;
        assert_eq!(outcome.lead_designation.unwrap().seat, Some(original_lead));
        assert_eq!(outcome.needs_you.unwrap(), 0);

        let project = data.project();
        block_on_without_tokio(data.submit_project_command(move |runtime| async move {
            runtime.revoke_project_lead(project, original_lead).await
        }))
        .expect("lead revocation succeeds");
        let revoked = block_on_without_tokio(data.load_project_home(selection));
        assert_eq!(
            revoked.lead_designation.unwrap().state,
            hull_core::ProjectLeadState::Revoked
        );

        let provision = block_on_without_tokio(data.restore_default_project_lead())
            .expect("revoked lead is restored");
        let restored_lead = provision
            .designation
            .seat
            .expect("restoration designates a fresh lead");
        assert_ne!(restored_lead, original_lead);
        let restored = block_on_without_tokio(data.load_project_home(selection));
        assert_eq!(restored.lead_designation.unwrap().seat, Some(restored_lead));
        let retained_seats = restored.seat_view.unwrap().seats;
        assert!(retained_seats.iter().any(|seat| seat.seat == original_lead));
        assert!(retained_seats.iter().any(|seat| seat.seat == restored_lead));
        host.shutdown_and_join();
        let _test_result = fs::remove_dir_all(root);
    }
}
