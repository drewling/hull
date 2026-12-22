//! Data model for the project home screen. Rendering and shell navigation remain shell-owned.

mod active_work;
mod root_recovery;
mod status;
pub(crate) use status::ProjectSeatStatus;

use active_work::{
    active_work_seat_freshness, active_work_seat_snapshot_is_current, carry_active_work_seat_facts,
};

use crate::runtime_data::{
    ProjectHomeLoadOutcome, ProjectLoadError, ProjectRecoveryIssue, ProjectRootRecoveryOutcome,
    ProjectSelection,
};
use hull_core::{ProjectId, SeatId, SeatView, SeatViewSnapshot, UsageTotals, ViewError};
use hull_core::{ProjectLeadDesignation, ProjectMissionSnapshot, ProjectRecord};
use hull_runtime::{ActiveWorkSeatFreshness, ProjectActiveWorkSnapshot};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub(crate) enum ProjectHomeSection<T> {
    Loading,
    Ready(T),
    Failed(ProjectLoadError),
}

impl<T> From<Result<T, ProjectLoadError>> for ProjectHomeSection<T> {
    fn from(result: Result<T, ProjectLoadError>) -> Self {
        result.map_or_else(Self::Failed, Self::Ready)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectHomeSeat {
    pub view: SeatView,
    pub role: Option<String>,
}

#[derive(Default)]
struct SeatRosterContext {
    roles: HashMap<SeatId, String>,
}

impl SeatRosterContext {
    fn from_roster(roster: &hull_core::ProjectRoster) -> Self {
        let mut context = Self::default();
        for seat in &roster.seats {
            context.roles.insert(seat.id, seat.role.clone());
        }
        context
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum ProjectHomeRow {
    Question(hull_core::DecisionId),
    Mission(hull_core::MissionId),
    /// Opens the project's Inbox when more questions wait than Project Home lists.
    Inbox(ProjectId),
}

/// Questions listed on Project Home before the rest are left to the Inbox.
pub(crate) const PROJECT_HOME_QUESTION_LIMIT: usize = 5;

#[derive(Default)]
pub(crate) struct MissionUsageRefresh {
    in_flight: bool,
    pending: bool,
}

impl MissionUsageRefresh {
    /// Returns true when a read should start. Any number of overlapping requests become one follow-up.
    pub(crate) fn request(&mut self) -> bool {
        if self.in_flight {
            self.pending = true;
            false
        } else {
            self.in_flight = true;
            true
        }
    }

    /// Ends the current read and reports whether one coalesced follow-up is needed.
    pub(crate) fn finish(&mut self) -> bool {
        self.in_flight = false;
        std::mem::take(&mut self.pending)
    }
}

/// Cost summed over every seat, or `None` while the seat snapshot is unavailable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProjectCostSummary {
    pub cost_microusd: u64,
    pub responses: u64,
    pub priced_responses: u64,
}

impl ProjectCostSummary {
    fn from_snapshot(snapshot: &SeatViewSnapshot) -> Option<Self> {
        if snapshot.availability != Ok(()) {
            return None;
        }
        Some(snapshot.seats.iter().fold(
            Self {
                cost_microusd: 0,
                responses: 0,
                priced_responses: 0,
            },
            |sum, seat| {
                Self {
                    cost_microusd: sum.cost_microusd.saturating_add(seat.usage.cost_microusd),
                    responses: sum.responses.saturating_add(seat.usage.responses),
                    priced_responses: sum
                        .priced_responses
                        .saturating_add(seat.usage.priced_responses),
                }
            },
        ))
    }
}

pub(crate) struct ProjectHomeModel {
    pub selection: ProjectSelection,
    pub project: ProjectId,
    pub fallback_name: String,
    pub metadata: ProjectHomeSection<ProjectRecord>,
    pub metadata_read: ProjectSelection,
    pub archived: Option<bool>,
    pub mission_tree: ProjectHomeSection<ProjectMissionSnapshot>,
    pub mission_tree_read: ProjectSelection,
    pub active_work: ProjectHomeSection<ProjectActiveWorkSnapshot>,
    pub active_work_read: ProjectSelection,
    pub folder_issue: Option<ProjectRecoveryIssue>,
    pub recovery_issue: Option<ProjectRecoveryIssue>,
    pub team_file_rejected: bool,
    pub mcp_failures: Vec<hull_runtime::McpServerFailure>,
    pub root_recovery_issue: Option<ProjectRecoveryIssue>,
    pub root_recovery_path: Option<PathBuf>,
    pub root_recovery_checking: bool,
    /// The last failed check; `None` when idle or recovered.
    pub root_recovery_result: Option<ProjectRootRecoveryOutcome>,
    pub lead_designation: ProjectHomeSection<ProjectLeadDesignation>,
    pub seats: ProjectHomeSection<Vec<ProjectHomeSeat>>,
    pub seats_read: ProjectSelection,
    pub needs_you: ProjectHomeSection<Vec<hull_core::DecisionSnapshot>>,
    pub active_work_expanded: bool,
    pub cost: Option<ProjectCostSummary>,
    pub mission_usage: ProjectHomeSection<UsageTotals>,
    pub mission_usage_mission: Option<hull_core::MissionId>,
    active_work_seat_freshness: Option<ActiveWorkSeatFreshness>,
}

pub(crate) fn scope_is_in_mission_snapshot(
    scope: hull_core::Scope,
    snapshot: &ProjectMissionSnapshot,
) -> bool {
    if snapshot.project != scope.project() {
        return false;
    }
    let Some(mission_id) = scope.mission() else {
        return false;
    };
    snapshot
        .missions
        .iter()
        .find(|mission| mission.id == mission_id)
        .is_some_and(|mission| {
            scope
                .slice()
                .is_none_or(|slice_id| mission.slices.iter().any(|slice| slice.id == slice_id))
        })
}

impl ProjectHomeModel {
    pub(crate) fn shows_missing_folder_recovery(&self) -> bool {
        self.root_recovery_issue == Some(ProjectRecoveryIssue::MissingRoot)
            && self.root_recovery_path.is_some()
    }

    pub(crate) fn shows_unavailable_folder_recovery(&self) -> bool {
        self.root_recovery_issue == Some(ProjectRecoveryIssue::RootUnavailable)
            && self.root_recovery_path.is_some()
    }

    pub(crate) fn new(selection: ProjectSelection, project_name: impl Into<String>) -> Self {
        Self {
            selection,
            project: selection.project(),
            fallback_name: project_name.into(),
            metadata: ProjectHomeSection::Loading,
            metadata_read: selection,
            archived: None,
            mission_tree: ProjectHomeSection::Loading,
            mission_tree_read: selection,
            active_work: ProjectHomeSection::Loading,
            active_work_read: selection,
            folder_issue: None,
            recovery_issue: None,
            team_file_rejected: false,
            mcp_failures: Vec::new(),
            root_recovery_issue: None,
            root_recovery_path: None,
            root_recovery_checking: false,
            root_recovery_result: None,
            lead_designation: ProjectHomeSection::Loading,
            seats: ProjectHomeSection::Loading,
            seats_read: selection,
            needs_you: ProjectHomeSection::Loading,
            active_work_expanded: false,
            cost: None,
            mission_usage: ProjectHomeSection::Loading,
            mission_usage_mission: None,
            active_work_seat_freshness: None,
        }
    }

    /// Starts another load of the same project. What is shown stays until the new read replaces
    /// it; only a failed section goes back to loading.
    pub(crate) fn reload(&mut self, selection: ProjectSelection, project_name: impl Into<String>) {
        fn retrying<T>(section: &mut ProjectHomeSection<T>) {
            if matches!(section, ProjectHomeSection::Failed(_)) {
                *section = ProjectHomeSection::Loading;
            }
        }
        self.selection = selection;
        self.fallback_name = project_name.into();
        self.metadata_read = selection;
        self.mission_tree_read = selection;
        self.active_work_read = selection;
        self.seats_read = selection;
        retrying(&mut self.metadata);
        retrying(&mut self.mission_tree);
        retrying(&mut self.active_work);
        retrying(&mut self.lead_designation);
        retrying(&mut self.seats);
        retrying(&mut self.needs_you);
    }

    pub(crate) fn begin_mission_usage_load(&mut self, mission: hull_core::MissionId) {
        self.mission_usage = ProjectHomeSection::Loading;
        self.mission_usage_mission = Some(mission);
    }

    pub(crate) fn apply_mission_usage(
        &mut self,
        selection: &ProjectSelection,
        mission: hull_core::MissionId,
        result: Result<UsageTotals, ProjectLoadError>,
    ) -> bool {
        if &self.selection != selection || self.mission_usage_mission != Some(mission) {
            return false;
        }
        self.mission_usage = match result {
            Ok(usage) => ProjectHomeSection::Ready(usage),
            Err(error) => ProjectHomeSection::Failed(error),
        };
        true
    }

    pub(crate) fn exact_visible_needs_you_count(&self) -> Option<usize> {
        match &self.needs_you {
            ProjectHomeSection::Ready(questions) => Some(questions.len()),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
        }
    }

    /// The questions Project Home lists, oldest first.
    pub(crate) fn listed_questions(&self) -> &[hull_core::DecisionSnapshot] {
        match &self.needs_you {
            ProjectHomeSection::Ready(questions) => {
                &questions[..questions.len().min(PROJECT_HOME_QUESTION_LIMIT)]
            }
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => &[],
        }
    }

    /// J/K stops in page order: questions, the Inbox link, then missions.
    pub(crate) fn selectable_rows(&self) -> Vec<ProjectHomeRow> {
        let mut rows: Vec<_> = self
            .listed_questions()
            .iter()
            .map(|question| ProjectHomeRow::Question(question.request.id))
            .collect();
        if self
            .exact_visible_needs_you_count()
            .is_some_and(|count| count > PROJECT_HOME_QUESTION_LIMIT)
        {
            rows.push(ProjectHomeRow::Inbox(self.project));
        }
        if let ProjectHomeSection::Ready(tree) = &self.mission_tree
            && !self.shows_unavailable_folder_recovery()
        {
            rows.extend(tree.missions.iter().map(|m| ProjectHomeRow::Mission(m.id)));
        }
        rows
    }

    pub(crate) fn role_for_seat(&self, project: ProjectId, seat: SeatId) -> Option<&str> {
        if self.project != project {
            return None;
        }
        match &self.seats {
            ProjectHomeSection::Ready(seats) => seats
                .iter()
                .find(|candidate| candidate.view.seat == seat)
                .and_then(|candidate| candidate.role.as_deref()),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
        }
    }

    /// The role line for a seat's header. The designated project lead reads "Project lead"
    /// whatever role string it was created with; every other seat shows its own role.
    pub(crate) fn header_role_for_seat(&self, project: ProjectId, seat: SeatId) -> Option<String> {
        if self.project == project
            && let ProjectHomeSection::Ready(designation) = &self.lead_designation
            && designation.state == hull_core::ProjectLeadState::Designated
            && designation.seat == Some(seat)
        {
            return Some("Project lead".to_owned());
        }
        self.role_for_seat(project, seat).map(str::to_owned)
    }

    /// Resolves header details from the current project-local roster and the seat's own pod.
    pub(crate) fn header_details_for_seat(
        &self,
        seat: &SeatView,
    ) -> (Option<String>, Option<String>) {
        let role = self.header_role_for_seat(seat.project, seat.seat);
        (role, seat.pod.as_ref().map(|pod| pod.name.clone()))
    }

    pub(crate) fn begin_root_recovery(&mut self) -> bool {
        if self.root_recovery_issue.is_none() || self.root_recovery_checking {
            return false;
        }
        self.root_recovery_checking = true;
        self.root_recovery_result = None;
        true
    }

    pub(crate) fn finish_root_recovery(&mut self, outcome: ProjectRootRecoveryOutcome) {
        if matches!(outcome, ProjectRootRecoveryOutcome::Recovered) {
            self.root_recovery_issue = None;
            self.root_recovery_path = None;
        }
        match outcome {
            ProjectRootRecoveryOutcome::StillMissing => {
                self.root_recovery_issue = Some(ProjectRecoveryIssue::MissingRoot);
            }
            ProjectRootRecoveryOutcome::StillUnavailable => {
                self.root_recovery_issue = Some(ProjectRecoveryIssue::RootUnavailable);
            }
            _ => {}
        }
        self.root_recovery_checking = false;
        self.root_recovery_result =
            (!matches!(outcome, ProjectRootRecoveryOutcome::Recovered)).then_some(outcome);
    }

    /// Applies independent home sections for the current selection.
    pub(crate) fn apply_sections(&mut self, outcome: ProjectHomeLoadOutcome) -> bool {
        if outcome.selection != self.selection {
            return false;
        }

        self.apply_section_data(outcome)
    }

    /// Applies a refresh for the selected project.
    pub(crate) fn apply_event_sections(&mut self, outcome: &ProjectHomeLoadOutcome) -> bool {
        if outcome.selection.project() != self.project {
            return false;
        }

        self.apply_section_data(outcome.clone())
    }

    fn apply_section_data(&mut self, outcome: ProjectHomeLoadOutcome) -> bool {
        root_recovery::apply(self, &outcome);
        self.active_work_read = outcome.selection;
        self.mission_tree_read = outcome.selection;
        self.metadata_read = outcome.selection;
        self.seats_read = outcome.selection;
        let ProjectHomeLoadOutcome {
            roster,
            seat_view,
            mission_tree,
            active_work,
            completed_work: _,
            lead_designation,
            needs_you,
            archived,
            folder_issue: _,
            folder_health_confirmed: _,
            recovery_issue,
            team_file_rejected,
            mcp_failures,
            ..
        } = outcome;
        if let Some(archived) = archived {
            self.archived = Some(archived);
        }
        if let Some(rejected) = team_file_rejected {
            self.team_file_rejected = rejected;
        }
        if let Some(failures) = mcp_failures {
            self.mcp_failures = failures;
        }
        let apply_active_work_seats = match &active_work {
            Ok(snapshot) if snapshot.project == self.project => {
                active_work_seat_snapshot_is_current(
                    &snapshot.seat_snapshot,
                    self.active_work_seat_freshness,
                )
            }
            Ok(_) | Err(_) => false,
        };
        let roster_context = self.apply_roster_projection(roster);
        self.apply_seat_view_projection(seat_view, &roster_context);
        self.mission_tree = match mission_tree {
            Ok(snapshot) if snapshot.project == self.project => ProjectHomeSection::Ready(snapshot),
            Ok(_) => ProjectHomeSection::Failed(ProjectLoadError::Busy),
            Err(error) => ProjectHomeSection::Failed(error),
        };
        self.apply_active_work_projection(active_work, apply_active_work_seats);
        self.recovery_issue = recovery_issue;
        self.lead_designation = match lead_designation {
            Ok(designation) => ProjectHomeSection::Ready(designation),
            Err(error) => ProjectHomeSection::Failed(error),
        };

        self.apply_needs_you(needs_you);
        true
    }

    fn apply_active_work_projection(
        &mut self,
        active_work: Result<ProjectActiveWorkSnapshot, ProjectLoadError>,
        apply_seats: bool,
    ) {
        let mut incoming = match active_work {
            Ok(snapshot) if snapshot.project == self.project => snapshot,
            Ok(_) => {
                self.active_work = ProjectHomeSection::Failed(ProjectLoadError::Busy);
                return;
            }
            Err(error) => {
                self.active_work = ProjectHomeSection::Failed(error);
                return;
            }
        };

        let current = match &self.active_work {
            ProjectHomeSection::Ready(snapshot) => Some(snapshot.clone()),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
        };

        if apply_seats {
            self.active_work_seat_freshness = active_work_seat_freshness(&incoming.seat_snapshot);
        } else if let Some(current) = current.as_ref() {
            carry_active_work_seat_facts(&mut incoming, current);
        } else {
            for item in &mut incoming.items {
                item.observed_active_seat_ids = Err(ViewError::Unknown);
                item.observed_active_seat_ids_coverage = Err(ViewError::Unknown);
                item.recorded_running_seat_ids = Err(ViewError::Unknown);
                item.recorded_running_seat_ids_coverage = Err(ViewError::Unknown);
            }
            if let Some(freshness) = self.active_work_seat_freshness {
                incoming.seat_snapshot = Ok(freshness);
            }
        }
        self.active_work = ProjectHomeSection::Ready(incoming);
    }

    fn apply_roster_projection(
        &mut self,
        roster: Result<hull_core::ProjectRoster, ProjectLoadError>,
    ) -> SeatRosterContext {
        let context = roster.as_ref().map_or_else(
            |_| SeatRosterContext::default(),
            SeatRosterContext::from_roster,
        );
        self.metadata = match roster {
            Ok(roster) => ProjectHomeSection::Ready(roster.project),
            Err(error) => ProjectHomeSection::Failed(error),
        };
        context
    }

    pub(crate) fn apply_retried_seats(
        &mut self,
        snapshot: SeatViewSnapshot,
        roster: hull_core::ProjectRoster,
    ) {
        self.apply_seat_view_projection(Ok(snapshot), &SeatRosterContext::from_roster(&roster));
    }

    fn apply_seat_view_projection(
        &mut self,
        seat_view: Result<SeatViewSnapshot, ProjectLoadError>,
        roster_context: &SeatRosterContext,
    ) {
        self.seats = match seat_view {
            Ok(snapshot) if snapshot.availability == Ok(()) => {
                self.cost = ProjectCostSummary::from_snapshot(&snapshot);
                ProjectHomeSection::Ready(
                    snapshot
                        .seats
                        .into_iter()
                        .map(|view| ProjectHomeSeat {
                            role: roster_context.roles.get(&view.seat).cloned(),
                            view,
                        })
                        .collect(),
                )
            }
            Ok(_) => {
                self.cost = None;
                ProjectHomeSection::Failed(ProjectLoadError::from(
                    hull_runtime::RuntimeError::InvalidProjectCommand,
                ))
            }
            Err(error) => {
                self.cost = None;
                ProjectHomeSection::Failed(error)
            }
        };
    }

    fn apply_needs_you(
        &mut self,
        needs_you: Result<Vec<hull_core::DecisionSnapshot>, ProjectLoadError>,
    ) {
        self.needs_you = match needs_you {
            Ok(questions) => ProjectHomeSection::Ready(questions),
            Err(error) => ProjectHomeSection::Failed(error),
        };
    }

    /// Update the seat and cost sections from the event consumer's coherent snapshot while
    /// preserving roster roles and the independent project-home sections.
    pub(crate) fn apply_seat_snapshot(&mut self, snapshot: &SeatViewSnapshot) -> bool {
        if snapshot.project != self.project
            || snapshot.availability != Ok(())
            || snapshot
                .seats
                .iter()
                .any(|seat| seat.project != self.project)
        {
            return false;
        }

        let roles = match &self.seats {
            ProjectHomeSection::Ready(seats) => seats
                .iter()
                .filter_map(|seat| seat.role.clone().map(|role| (seat.view.seat, role)))
                .collect::<HashMap<_, _>>(),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => HashMap::new(),
        };
        self.cost = ProjectCostSummary::from_snapshot(snapshot);
        self.seats = ProjectHomeSection::Ready(
            snapshot
                .seats
                .iter()
                .cloned()
                .map(|view| ProjectHomeSeat {
                    role: roles.get(&view.seat).cloned(),
                    view,
                })
                .collect(),
        );
        true
    }

    pub(crate) fn project_name(&self) -> &str {
        match &self.metadata {
            ProjectHomeSection::Ready(project) => &project.name,
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => &self.fallback_name,
        }
    }

    pub(crate) fn project_root(&self) -> Option<&Path> {
        match &self.metadata {
            ProjectHomeSection::Ready(project) => Some(project.root.as_path()),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
        }
    }
}

#[cfg(test)]
mod tests;
