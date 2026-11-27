use hull_core::{
    ProjectCompletedWorkItem, ProjectId, ProjectLeadDesignation, ProjectMissionSnapshot,
    ProjectRoster, SeatViewSnapshot,
};

use crate::{
    DecisionReadContext, ProjectActiveWorkSnapshot, Runtime, RuntimeError,
    project_active_work::project_active_work_snapshot_with_seat_view,
};

/// Independent Project Home sections, so a failed read does not erase successful sections.
pub struct ProjectHomeSnapshot {
    pub seat_view: Result<SeatViewSnapshot, RuntimeError>,
    pub roster: Result<ProjectRoster, RuntimeError>,
    pub mission_tree: Result<ProjectMissionSnapshot, RuntimeError>,
    pub active_work: Result<ProjectActiveWorkSnapshot, RuntimeError>,
    pub completed_work: Result<Vec<ProjectCompletedWorkItem>, RuntimeError>,
    pub lead_designation: Result<ProjectLeadDesignation, RuntimeError>,
    pub needs_you: Result<usize, RuntimeError>,
    pub mcp_failures: Result<Vec<crate::McpServerFailure>, RuntimeError>,
}

impl Runtime {
    /// Loads Project Home sections after first reading the cursor-bearing seat snapshot.
    pub async fn project_home_snapshot(
        &self,
        project: ProjectId,
        seat_limit: usize,
    ) -> ProjectHomeSnapshot {
        // Read the cursor-bearing snapshot first. Every other section read is started only after this
        // barrier, so an event page cannot be acknowledged with metadata, decisions, or plans read
        // from before the page's committed state.
        let seat_view = self.seat_view_snapshot(project, seat_limit).await;
        let roster = self.project_roster(project, seat_limit);
        let mission_tree = self.project_mission_snapshot(project);
        let needs_you = async {
            let context = DecisionReadContext::for_local_user(vec![project])?;
            self.decision_inbox_count(&context).await
        };
        let active_work = async {
            match &seat_view {
                Ok(snapshot) => {
                    self.project_active_work_snapshot_with_seat_view(project, snapshot)
                        .await
                }
                Err(_) => self.project_active_work_snapshot(project).await,
            }
        };
        let completed_work =
            self.project_completed_work(project, crate::PROJECT_COMPLETED_WORK_PAGE_SIZE + 1, 0);
        let lead_designation = self.project_lead_designation(project);
        let (roster, mission_tree, active_work, completed_work, lead_designation, needs_you) = tokio::join!(
            roster,
            mission_tree,
            active_work,
            completed_work,
            lead_designation,
            needs_you
        );
        ProjectHomeSnapshot {
            seat_view,
            roster,
            mission_tree,
            active_work,
            completed_work,
            lead_designation,
            needs_you,
            mcp_failures: self.project_mcp_failures(project),
        }
    }

    /// Reads Active work using the supplied seat snapshot instead of loading it again.
    /// A snapshot for another project is treated as unknown, never reused.
    ///
    /// # Errors
    /// Returns an error if shutdown prevents the read or the Store work projection fails.
    pub async fn project_active_work_snapshot_with_seat_view(
        &self,
        project: ProjectId,
        seat_snapshot: &SeatViewSnapshot,
    ) -> Result<ProjectActiveWorkSnapshot, RuntimeError> {
        let work = self
            .store_call(move |store| store.project_active_work(project))
            .await?;
        Ok(project_active_work_snapshot_with_seat_view(
            work,
            seat_snapshot,
            &self.observed_project_runs(project),
        ))
    }
}
