//! Project-home Runtime adapters. Each section retains its own read result so partial data is
//! represented honestly instead of turning a failed query into an empty section.

use super::{ProjectLoadError, ReadAdmission, RuntimeProjectData};
use hull_core::{ProjectId, SeatViewSnapshot, Timestamp};
use hull_runtime::{DecisionInboxFilter, DecisionInboxPage, DecisionReadContext, Runtime};
use hull_store::ProjectRoster;

pub(crate) struct ProjectHomeLoadOutcome {
    pub selection: super::ProjectSelection,
    pub roster: Result<ProjectRoster, ProjectLoadError>,
    pub seat_view: Result<SeatViewSnapshot, ProjectLoadError>,
    pub needs_you: Result<DecisionInboxPage, ProjectLoadError>,
    pub observed_at: Timestamp,
}

impl RuntimeProjectData {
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
        let project = selection.project();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            load_project_home_sources(runtime, selection, project).await
        });
        task.await
            .unwrap_or_else(|_| ProjectHomeLoadOutcome::stopped(selection))
    }
}

async fn load_project_home_sources(
    runtime: Runtime,
    selection: super::ProjectSelection,
    project: ProjectId,
) -> ProjectHomeLoadOutcome {
    let roster = runtime.project_roster(project, super::PROJECT_SEAT_LIMIT);
    let seat_view = runtime.seat_view_snapshot(project, super::PROJECT_SEAT_LIMIT);
    let needs_you = async {
        let context = DecisionReadContext::for_local_user(vec![project])?;
        runtime
            .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 100)
            .await
    };
    let (roster, seat_view, needs_you) = tokio::join!(roster, seat_view, needs_you);
    ProjectHomeLoadOutcome {
        selection,
        roster: roster.map_err(ProjectLoadError::from),
        seat_view: seat_view.map_err(ProjectLoadError::from),
        needs_you: needs_you.map_err(ProjectLoadError::from),
        observed_at: Timestamp::now(),
    }
}

impl ProjectHomeLoadOutcome {
    fn busy(selection: super::ProjectSelection) -> Self {
        Self {
            selection,
            roster: Err(ProjectLoadError::Busy),
            seat_view: Err(ProjectLoadError::Busy),
            needs_you: Err(ProjectLoadError::Busy),
            observed_at: Timestamp::now(),
        }
    }

    fn stopped(selection: super::ProjectSelection) -> Self {
        Self {
            selection,
            roster: Err(ProjectLoadError::ExecutorStopped),
            seat_view: Err(ProjectLoadError::ExecutorStopped),
            needs_you: Err(ProjectLoadError::ExecutorStopped),
            observed_at: Timestamp::now(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::block_on_without_tokio;
    use super::super::{ProjectSelection, RuntimeHost};
    use hull_core::CommandId;
    use std::fs;
    use uuid::Uuid;

    #[test]
    fn project_home_adapter_reads_project_roster_seats_and_needs_you() {
        let root = std::env::temp_dir().join(format!("hull-project-home-{}", Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
        let data = host.data();
        let selection = ProjectSelection::new(data.project(), CommandId::new());
        let outcome = block_on_without_tokio(data.load_project_home(selection));
        assert_eq!(outcome.selection, selection);
        let roster = outcome.roster.expect("project metadata loads");
        assert_eq!(roster.project.id, data.project());
        assert_ne!(roster.project.name, "");
        assert_eq!(
            outcome.seat_view.unwrap().seats,
            Vec::<hull_core::SeatView>::new()
        );
        assert_eq!(
            outcome.needs_you.unwrap().decisions,
            Vec::<hull_core::DecisionSnapshot>::new()
        );
        host.shutdown_and_join();
        let _ = fs::remove_dir_all(root);
    }
}
