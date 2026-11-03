//! Project-home Runtime adapters. Each section retains its own read result so partial data is
//! represented honestly instead of turning a failed query into an empty section.

use super::{
    ProjectLoadError, ProjectRecoveryIssue, ProjectRootRecoveryOutcome, ReadAdmission,
    RuntimeProjectData,
};
use hull_core::{ProjectId, SeatViewSnapshot, Timestamp, TodoPlan, ViewAvailability};
use hull_runtime::ProjectRoster;
use hull_runtime::{DecisionInboxFilter, DecisionInboxPage, DecisionReadContext, Runtime};
use hull_runtime::{
    ProjectActiveWorkSnapshot, ProjectLeadDesignation, ProjectMissionSnapshot,
    ProjectRecentlyDoneSnapshot, WorkSnapshot,
};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct ProjectHomeLoadOutcome {
    pub selection: super::ProjectSelection,
    pub roster: Result<ProjectRoster, ProjectLoadError>,
    pub seat_view: Result<SeatViewSnapshot, ProjectLoadError>,
    pub mission_tree: Result<ProjectMissionSnapshot, ProjectLoadError>,
    pub active_work: Result<ProjectActiveWorkSnapshot, ProjectLoadError>,
    pub lead_designation: Result<ProjectLeadDesignation, ProjectLoadError>,
    pub needs_you: Result<DecisionInboxPage, ProjectLoadError>,
    pub todo_plans: Result<Vec<ProjectHomeTodo>, ProjectLoadError>,
    pub recently_done: Result<ProjectRecentlyDoneSnapshot, ProjectLoadError>,
    pub folder_issue: Option<ProjectRecoveryIssue>,
    /// False when the Store root or filesystem health could not be conclusively observed.
    pub folder_health_confirmed: bool,
    /// The startup folder retained for a rootless legacy project, raw if it is no longer accessible.
    pub legacy_rootless_fallback_path: Option<PathBuf>,
    pub legacy_rootless_fallback_verified: bool,
    pub recovery_issue: Option<ProjectRecoveryIssue>,
    pub observed_at: Timestamp,
}

#[derive(Clone)]
pub(crate) struct ProjectHomeTodo {
    pub seat: hull_core::SeatId,
    pub seat_name: String,
    pub plan: Result<TodoPlan, ProjectLoadError>,
}

impl RuntimeProjectData {
    /// Reads the durable work record through Runtime for an opened Recently done detail.
    pub async fn work_snapshot(
        &self,
        task: hull_core::TaskId,
    ) -> Result<WorkSnapshot, ProjectLoadError> {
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
                    .work_snapshot(project, task, 100)
                    .await
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(super::map_join_error)?
    }

    /// Loads metadata, seat usage/status, and actionable decisions independently through the
    /// existing Runtime facade. Each source preserves its own failure state for partial rendering.
    #[allow(dead_code, reason = "Consumed by project-home view wiring")]
    pub async fn load_project_home(
        &self,
        selection: super::ProjectSelection,
    ) -> ProjectHomeLoadOutcome {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return ProjectHomeLoadOutcome::busy(selection),
            ReadAdmission::Closed => return ProjectHomeLoadOutcome::stopped(selection),
        };
        let runtime = self.runtime.clone();
        let project_contexts = self.project_contexts.clone();
        let project = selection.project();
        let legacy_rootless_fallback_path = project_contexts.legacy_rootless_fallback_path(project);
        let task = self.executor.spawn(async move {
            let _guard = guard;
            let cached_issue = project_contexts.recovery_issue(project).await;
            load_project_home_sources(
                runtime,
                selection,
                project,
                cached_issue,
                legacy_rootless_fallback_path,
            )
            .await
        });
        task.await.unwrap_or_else(|error| {
            ProjectHomeLoadOutcome::task_failed(selection, std::sync::Arc::new(error))
        })
    }

    pub async fn load_mission_usage(
        &self,
        mission: hull_core::MissionId,
    ) -> Result<hull_core::SeatUsage, ProjectLoadError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .mission_usage(project, mission)
                    .await
                    .map_err(ProjectLoadError::from)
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
                let _ = started.send(());
                let _ = release.await;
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

    #[cfg(test)]
    async fn revoke_default_project_lead_for_test(
        &self,
        seat: hull_core::SeatId,
    ) -> Result<(), ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                runtime
                    .revoke_project_lead(project, seat)
                    .await
                    .map(|_| ())
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(super::map_join_error)?
    }
}

async fn observed_project_root_issue(
    roster: &ProjectRoster,
    legacy_rootless_fallback_path: Option<PathBuf>,
) -> (Option<ProjectRecoveryIssue>, bool, Option<PathBuf>, bool) {
    match roster.project.root.clone() {
        None => match legacy_rootless_fallback_path {
            Some(path) => match super::project_contexts::canonical_project_root(path.clone()).await
            {
                Ok(verified_path) => (None, true, Some(verified_path), true),
                Err(super::project_contexts::RootHealth::Missing) => (
                    Some(ProjectRecoveryIssue::MissingRoot),
                    true,
                    Some(path),
                    false,
                ),
                Err(super::project_contexts::RootHealth::Unavailable) => (
                    Some(ProjectRecoveryIssue::RootUnavailable),
                    true,
                    Some(path),
                    false,
                ),
                Err(super::project_contexts::RootHealth::Unknown) => (
                    Some(ProjectRecoveryIssue::RootUnavailable),
                    false,
                    Some(path),
                    false,
                ),
            },
            None => (Some(ProjectRecoveryIssue::MissingRoot), true, None, false),
        },
        Some(root) => match super::project_contexts::canonical_project_root(root).await {
            Ok(_) => (None, true, None, false),
            Err(super::project_contexts::RootHealth::Missing) => {
                (Some(ProjectRecoveryIssue::MissingRoot), true, None, false)
            }
            Err(super::project_contexts::RootHealth::Unavailable) => (
                Some(ProjectRecoveryIssue::RootUnavailable),
                true,
                None,
                false,
            ),
            Err(super::project_contexts::RootHealth::Unknown) => (None, false, None, false),
        },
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
    legacy_rootless_fallback_path: Option<PathBuf>,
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
        runtime
            .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 100)
            .await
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
    let recently_done = async {
        runtime
            .project_recently_done(project)
            .await
            .map_err(ProjectLoadError::from)
    };
    let lead_designation = runtime.project_lead_designation(project);
    let todo_plans = async {
        match &seat_view {
            Ok(snapshot) if snapshot.availability == ViewAvailability::Available(()) => {
                load_todo_plans(runtime.clone(), project, &snapshot.seats).await
            }
            Ok(_) => Err(ProjectLoadError::from(
                hull_runtime::RuntimeError::InvalidProjectCommand,
            )),
            Err(error) => Err(ProjectLoadError::Runtime(Arc::clone(error))),
        }
    };
    let (roster, mission_tree, active_work, lead_designation, needs_you, todo_plans, recently_done) = tokio::join!(
        roster,
        mission_tree,
        active_work,
        lead_designation,
        needs_you,
        todo_plans,
        recently_done
    );
    let roster = roster.map_err(Arc::new);
    let needs_you = needs_you.map_err(Arc::new);
    let (
        folder_issue,
        folder_health_confirmed,
        legacy_rootless_fallback_path,
        legacy_rootless_fallback_verified,
    ) = match &roster {
        Ok(roster) if roster.project.id == project => {
            let fallback_path = if roster.project.root.is_none() {
                legacy_rootless_fallback_path
            } else {
                None
            };
            observed_project_root_issue(roster, fallback_path).await
        }
        _ => (None, false, None, false),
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
        lead_designation: lead_designation.map_err(ProjectLoadError::from),
        needs_you: needs_you.map_err(ProjectLoadError::Runtime),
        todo_plans,
        recently_done,
        folder_issue,
        folder_health_confirmed,
        legacy_rootless_fallback_path,
        legacy_rootless_fallback_verified,
        recovery_issue,
        observed_at: Timestamp::now(),
    }
}

async fn load_todo_plans(
    runtime: Runtime,
    project: ProjectId,
    seats: &[hull_core::SeatView],
) -> Result<Vec<ProjectHomeTodo>, ProjectLoadError> {
    let context =
        DecisionReadContext::for_local_user(vec![project]).map_err(ProjectLoadError::from)?;
    let seat_ids = seats.iter().map(|seat| seat.seat).collect::<Vec<_>>();
    let plans = runtime
        .seat_todo_plans_for_user(&context, project, &seat_ids)
        .await
        .map_err(ProjectLoadError::from)?;

    Ok(seats
        .iter()
        .zip(plans)
        .map(|(seat, plan)| ProjectHomeTodo {
            seat: seat.seat,
            seat_name: seat.display_name.clone(),
            plan: plan.map_err(ProjectLoadError::from),
        })
        .collect())
}

impl ProjectHomeLoadOutcome {
    fn busy(selection: super::ProjectSelection) -> Self {
        Self {
            selection,
            roster: Err(ProjectLoadError::Busy),
            seat_view: Err(ProjectLoadError::Busy),
            mission_tree: Err(ProjectLoadError::Busy),
            active_work: Err(ProjectLoadError::Busy),
            lead_designation: Err(ProjectLoadError::Busy),
            needs_you: Err(ProjectLoadError::Busy),
            todo_plans: Err(ProjectLoadError::Busy),
            recently_done: Err(ProjectLoadError::Busy),
            folder_issue: None,
            folder_health_confirmed: false,
            legacy_rootless_fallback_path: None,
            legacy_rootless_fallback_verified: false,
            recovery_issue: None,
            observed_at: Timestamp::now(),
        }
    }

    fn stopped(selection: super::ProjectSelection) -> Self {
        Self {
            selection,
            roster: Err(ProjectLoadError::ExecutorStopped),
            seat_view: Err(ProjectLoadError::ExecutorStopped),
            mission_tree: Err(ProjectLoadError::ExecutorStopped),
            active_work: Err(ProjectLoadError::ExecutorStopped),
            lead_designation: Err(ProjectLoadError::ExecutorStopped),
            needs_you: Err(ProjectLoadError::ExecutorStopped),
            todo_plans: Err(ProjectLoadError::ExecutorStopped),
            recently_done: Err(ProjectLoadError::ExecutorStopped),
            folder_issue: None,
            folder_health_confirmed: false,
            legacy_rootless_fallback_path: None,
            legacy_rootless_fallback_verified: false,
            recovery_issue: None,
            observed_at: Timestamp::now(),
        }
    }

    fn task_failed(selection: super::ProjectSelection, error: Arc<tokio::task::JoinError>) -> Self {
        Self {
            selection,
            roster: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            seat_view: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            mission_tree: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            active_work: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            lead_designation: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            needs_you: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            todo_plans: Err(ProjectLoadError::TaskFailed(Arc::clone(&error))),
            recently_done: Err(ProjectLoadError::TaskFailed(error)),
            folder_issue: None,
            folder_health_confirmed: false,
            legacy_rootless_fallback_path: None,
            legacy_rootless_fallback_verified: false,
            recovery_issue: None,
            observed_at: Timestamp::now(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::block_on_without_tokio;
    use super::super::{ProjectRootRecoveryOutcome, ProjectSelection, RuntimeHost};
    use hull_core::CommandId;
    use hull_runtime::RuntimeCommand;
    use std::fs;
    use uuid::Uuid;

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "Keeps the full root-recovery lifecycle in one end-to-end test"
    )]
    async fn project_home_retries_missing_and_unavailable_roots_before_recovery() {
        let temp = tempfile::tempdir().expect("fixture directory is created");
        let data_dir = temp.path().join("data");
        let secondary_root = temp.path().join("secondary-root");
        fs::create_dir_all(&data_dir).expect("data directory is created");
        fs::create_dir_all(&secondary_root).expect("secondary root is created");
        let mut host = RuntimeHost::start_at(data_dir).expect("runtime host starts");
        let data = super::super::test_support::create_host_project(&host);
        data.project_contexts
            .ensure(data.project())
            .await
            .expect("baseline project context opens");
        let secondary_project = hull_core::ProjectId::new();
        data.runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project: secondary_project,
                name: "Secondary".to_owned(),
                root: Some(secondary_root.clone()),
            })
            .await
            .expect("secondary project is created");
        fs::remove_dir_all(&secondary_root).expect("secondary root is removed");

        let secondary = data.for_project(secondary_project, "Secondary");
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
        assert_eq!(
            secondary.retry_project_root_recovery().await,
            ProjectRootRecoveryOutcome::StillMissing
        );
        assert_eq!(
            data.project_contexts
                .recovery_issue(secondary_project)
                .await,
            Some(super::super::ProjectRecoveryIssue::MissingRoot)
        );
        fs::write(&secondary_root, "not a directory")
            .expect("a file at the registered root is unavailable as a project folder");
        assert_eq!(
            secondary.retry_project_root_recovery().await,
            ProjectRootRecoveryOutcome::StillUnavailable
        );
        assert_eq!(
            data.project_contexts
                .recovery_issue(secondary_project)
                .await,
            Some(super::super::ProjectRecoveryIssue::RootUnavailable)
        );
        fs::remove_file(&secondary_root).expect("the invalid root fixture is removed");
        fs::create_dir_all(&secondary_root).expect("original project root is restored");
        assert_eq!(
            secondary.retry_project_root_recovery().await,
            ProjectRootRecoveryOutcome::Recovered,
            "retry completes only after context opening and startup reconciliation"
        );
        let recovered_roster = data
            .runtime
            .project_roster(secondary_project, 1)
            .await
            .expect("the original project remains registered");
        let recovered_root = recovered_roster
            .project
            .root
            .as_deref()
            .expect("recovered project keeps its registered root");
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
        let mut host = RuntimeHost::start_at(data_dir).expect("runtime host starts");
        let data = host.data();
        let secondary_project = hull_core::ProjectId::new();
        data.runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project: secondary_project,
                name: "Secondary".to_owned(),
                root: Some(secondary_root.clone()),
            })
            .await
            .expect("secondary project is created");
        fs::remove_dir_all(&secondary_root).expect("secondary root is removed");
        data.runtime
            .submit(RuntimeCommand::ArchiveProject {
                command_id: CommandId::new(),
                project: secondary_project,
                archived: true,
            })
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
        let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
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
        let recently_done = outcome
            .recently_done
            .expect("Recently done projection loads");
        assert_eq!(recently_done.project, data.project());
        assert_eq!(recently_done.items.len(), 0);
        assert!(!recently_done.has_more);
        let missions = outcome.mission_tree.expect("project missions load");
        assert_eq!(missions.project, data.project());
        assert!(matches!(missions.missions.as_slice(), []));
        let seats = outcome.seat_view.unwrap().seats;
        assert_eq!(seats.len(), 1);
        assert_eq!(seats[0].display_name, "Lead");
        let original_lead = seats[0].seat;
        assert_eq!(outcome.lead_designation.unwrap().seat, Some(original_lead));
        assert_eq!(
            outcome.needs_you.unwrap().decisions,
            Vec::<hull_core::DecisionSnapshot>::new()
        );
        let todos = outcome.todo_plans.unwrap();
        assert_eq!(todos.len(), 1);
        assert_eq!(todos[0].seat, seats[0].seat);
        assert!(todos[0].plan.is_ok());

        block_on_without_tokio(data.revoke_default_project_lead_for_test(original_lead))
            .expect("lead revocation succeeds");
        let revoked = block_on_without_tokio(data.load_project_home(selection));
        assert_eq!(
            revoked.lead_designation.unwrap().state,
            hull_runtime::ProjectLeadState::Revoked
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
        let _ = fs::remove_dir_all(root);
    }
}
