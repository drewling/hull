use hull_core::{
    ProjectId, ProjectLeadDesignation, ProjectMissionSnapshot, ProjectRoster, SeatViewSnapshot,
};

use crate::{
    DecisionReadContext, ProjectActiveWorkSnapshot, ProjectCompletedWorkPage, RootHealth, Runtime,
    RuntimeError, canonical_project_root,
    project_active_work::project_active_work_snapshot_with_seat_view,
};

/// Independent Project Home sections, so a failed read does not erase successful sections.
pub struct ProjectHomeSnapshot {
    pub seat_view: Result<SeatViewSnapshot, RuntimeError>,
    pub roster: Result<ProjectRoster, RuntimeError>,
    pub mission_tree: Result<ProjectMissionSnapshot, RuntimeError>,
    pub active_work: Result<ProjectActiveWorkSnapshot, RuntimeError>,
    pub completed_work: Result<ProjectCompletedWorkPage, RuntimeError>,
    pub lead_designation: Result<ProjectLeadDesignation, RuntimeError>,
    pub needs_you: Result<usize, RuntimeError>,
    pub archived: Result<bool, RuntimeError>,
    pub folder_health: Result<(), RootHealth>,
    pub suppress_folder_issues: bool,
    pub team_file_rejected: Option<bool>,
    pub host_mcp_failures: Result<Vec<crate::McpServerFailure>, RuntimeError>,
}

impl Runtime {
    /// Loads Project Home sections after first reading the cursor-bearing seat snapshot.
    pub async fn project_home_snapshot(
        &self,
        project: ProjectId,
        seat_limit: usize,
        has_cached_recovery_issue: bool,
    ) -> ProjectHomeSnapshot {
        // Read the cursor-bearing snapshot first. Every other section read is started only after this
        // barrier, so an event page cannot be acknowledged with metadata, decisions, or plans read
        // from before the page's committed state.
        let seat_view = self.seat_view_snapshot(project, seat_limit).await;
        let roster = self.project_roster_with_team_definition_issue(project, seat_limit);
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
        let completed_work = self.project_completed_work_page(project, 0);
        let lead_designation = self.project_lead_designation(project);
        let (
            roster,
            mission_tree,
            active_work,
            completed_work,
            lead_designation,
            needs_you,
            archived,
        ) = tokio::join!(
            roster,
            mission_tree,
            active_work,
            completed_work,
            lead_designation,
            needs_you,
            self.project_is_archived(project)
        );
        let team_file_rejected = roster
            .as_ref()
            .ok()
            .map(|(_, issue)| *issue == Some(crate::ProjectTeamDefinitionIssueKind::InvalidFile));
        let roster = roster.map(|(roster, _)| roster);
        let host_mcp_failures = self
            .inner
            .mcp_failures
            .read()
            .map(|failures| failures.get(&None).cloned().unwrap_or_default())
            .map_err(|_| RuntimeError::StoreWorkerFailed);
        let folder_health = match &roster {
            Ok(roster) if roster.project.id == project => {
                canonical_project_root(roster.project.root.clone())
                    .await
                    .map(drop)
            }
            _ => Err(RootHealth::Unknown),
        };
        let suppress_folder_issues = (matches!(
            folder_health,
            Err(RootHealth::Missing | RootHealth::Unavailable)
        ) || has_cached_recovery_issue)
            && matches!(&archived, Ok(true));
        ProjectHomeSnapshot {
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
            host_mcp_failures,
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
