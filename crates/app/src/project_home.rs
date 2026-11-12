//! Data model for the project home screen. Rendering and shell navigation remain shell-owned.

mod active_work;
mod root_recovery;

use active_work::{
    active_work_seat_freshness, active_work_seat_snapshot_is_current, carry_active_work_seat_facts,
    update_active_work_seat_facts,
};

use crate::runtime_data::{
    ProjectHomeLoadOutcome, ProjectLoadError, ProjectRecoveryIssue, ProjectRootRecoveryOutcome,
    ProjectSelection,
};
use hull_core::{
    DecisionId, DecisionSnapshot, PodId, ProjectId, SeatId, SeatView, SeatViewSnapshot,
    UsageTotals, ViewError,
};
use hull_core::{PodRecord, ProjectLeadDesignation, ProjectMissionSnapshot, ProjectRecord};
use hull_runtime::{ActiveWorkSeatFreshness, ProjectActiveWorkSnapshot};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub(crate) enum ProjectHomeSection<T> {
    Loading,
    Ready(T),
    Failed(ProjectLoadError),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum ProjectLeadRestoreState {
    #[default]
    Idle,
    Restoring,
    Failed(String),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ProjectRootRecoveryFeedback {
    #[default]
    Idle,
    Checking,
    StillMissing,
    StillUnavailable,
    CouldNotCheck,
    CouldNotFinishRecovery,
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectHomeSeat {
    pub view: SeatView,
    pub role: Option<String>,
    pub pod: Option<PodId>,
}

struct SeatRosterContext {
    roles: HashMap<SeatId, String>,
    pods: HashMap<SeatId, Option<PodId>>,
    requester_names: HashMap<SeatId, String>,
}

#[derive(Clone, Debug)]
pub(crate) struct NeedsYouRow {
    pub decision: DecisionSnapshot,
    pub requester_name: Option<String>,
    pub waiting_seconds: i64,
}

pub(crate) const NEEDS_YOU_PREVIEW_COUNT: usize = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectHomeRow {
    NeedsYou(hull_core::DecisionId),
}

impl ProjectHomeRow {
    pub(crate) fn focus_key(self) -> String {
        match self {
            Self::NeedsYou(decision) => format!("project-home-decision-{}", decision.as_uuid()),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct NeedsYouSection {
    pub rows: Vec<NeedsYouRow>,
    /// Present when the bounded first page has more rows. Counts must not infer an exact total.
    pub next: Option<DecisionId>,
}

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

pub(crate) fn mission_usage_line(usage: &UsageTotals) -> String {
    let Some(cost) = crate::format::usage_label(usage) else {
        return "No usage yet".to_owned();
    };
    let tokens = usage
        .input_tokens
        .saturating_add(usage.output_tokens)
        .saturating_add(usage.cache_read_tokens)
        .saturating_add(usage.cache_write_tokens);
    format!("{cost} · {tokens} tokens")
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
    pub pods: ProjectHomeSection<Vec<PodRecord>>,
    pub mission_tree: ProjectHomeSection<ProjectMissionSnapshot>,
    pub active_work: ProjectHomeSection<ProjectActiveWorkSnapshot>,
    pub completed_work: ProjectHomeSection<Vec<hull_core::WorkSnapshot>>,
    pub completed_work_offset: usize,
    pub accepting_work: Option<hull_core::TaskId>,
    pub acceptance_error: Option<String>,
    pub acceptance_notice: Option<String>,
    pub folder_issue: Option<ProjectRecoveryIssue>,
    pub recovery_issue: Option<ProjectRecoveryIssue>,
    pub mcp_failures: Vec<hull_runtime::McpServerFailure>,
    pub root_recovery_issue: Option<ProjectRecoveryIssue>,
    pub root_recovery_path: Option<PathBuf>,
    pub root_recovery_feedback: ProjectRootRecoveryFeedback,
    pub lead_designation: ProjectHomeSection<ProjectLeadDesignation>,
    pub lead_restore: ProjectLeadRestoreState,
    pub seats: ProjectHomeSection<Vec<ProjectHomeSeat>>,
    pub needs_you: ProjectHomeSection<NeedsYouSection>,
    pub needs_you_expanded: bool,
    pub active_work_expanded: bool,
    pub selected_row: Option<ProjectHomeRow>,
    pub cost: Option<ProjectCostSummary>,
    pub mission_usage: ProjectHomeSection<UsageTotals>,
    pub mission_usage_mission: Option<hull_core::MissionId>,
    mission_usage_generation: u64,
    pub snoozed: HashSet<hull_core::DecisionId>,
    metadata_cursor: Option<hull_core::EventCursor>,
    lead_cursor: Option<hull_core::EventCursor>,
    mission_tree_cursor: Option<hull_core::EventCursor>,
    active_work_cursor: Option<hull_core::EventCursor>,
    active_work_seat_freshness: Option<ActiveWorkSeatFreshness>,
    needs_you_cursor: Option<hull_core::EventCursor>,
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

pub(crate) fn home_seat_snapshot_is_current(
    snapshot_cursor: Option<hull_core::EventCursor>,
    latest_applied_cursor: Option<hull_core::EventCursor>,
) -> bool {
    match (snapshot_cursor, latest_applied_cursor) {
        (Some(snapshot), applied) => projection_cursor_is_current(snapshot, applied),
        (None, Some(_)) => false,
        _ => true,
    }
}

pub(crate) fn projection_cursor_is_current(
    candidate: hull_core::EventCursor,
    latest_applied: Option<hull_core::EventCursor>,
) -> bool {
    latest_applied.is_none_or(|latest| candidate >= latest)
}

fn home_outcome_cursor(outcome: &ProjectHomeLoadOutcome) -> Option<hull_core::EventCursor> {
    outcome
        .seat_view
        .as_ref()
        .ok()
        .filter(|snapshot| snapshot.project == outcome.selection.project())
        .map(|snapshot| snapshot.cursor)
}

impl ProjectHomeModel {
    pub(crate) fn new(selection: ProjectSelection, project_name: impl Into<String>) -> Self {
        Self {
            selection,
            project: selection.project(),
            fallback_name: project_name.into(),
            metadata: ProjectHomeSection::Loading,
            pods: ProjectHomeSection::Loading,
            mission_tree: ProjectHomeSection::Loading,
            active_work: ProjectHomeSection::Loading,
            completed_work: ProjectHomeSection::Loading,
            completed_work_offset: 0,
            accepting_work: None,
            acceptance_error: None,
            acceptance_notice: None,
            folder_issue: None,
            recovery_issue: None,
            mcp_failures: Vec::new(),
            root_recovery_issue: None,
            root_recovery_path: None,
            root_recovery_feedback: ProjectRootRecoveryFeedback::Idle,
            lead_designation: ProjectHomeSection::Loading,
            lead_restore: ProjectLeadRestoreState::Idle,
            seats: ProjectHomeSection::Loading,
            needs_you: ProjectHomeSection::Loading,
            needs_you_expanded: false,
            active_work_expanded: false,
            selected_row: None,
            cost: None,
            mission_usage: ProjectHomeSection::Loading,
            mission_usage_mission: None,
            mission_usage_generation: 0,
            snoozed: HashSet::new(),
            metadata_cursor: None,
            lead_cursor: None,
            mission_tree_cursor: None,
            active_work_cursor: None,
            active_work_seat_freshness: None,
            needs_you_cursor: None,
        }
    }

    pub(crate) fn begin_mission_usage_load(&mut self, mission: hull_core::MissionId) -> u64 {
        self.mission_usage_generation = self.mission_usage_generation.wrapping_add(1);
        self.mission_usage = ProjectHomeSection::Loading;
        self.mission_usage_mission = Some(mission);
        self.mission_usage_generation
    }

    pub(crate) fn apply_mission_usage(
        &mut self,
        selection: &ProjectSelection,
        mission: hull_core::MissionId,
        generation: u64,
        result: Result<UsageTotals, ProjectLoadError>,
    ) -> bool {
        if &self.selection != selection
            || self.mission_usage_mission != Some(mission)
            || self.mission_usage_generation != generation
        {
            return false;
        }
        self.mission_usage = match result {
            Ok(usage) => ProjectHomeSection::Ready(usage),
            Err(error) => ProjectHomeSection::Failed(error),
        };
        true
    }

    pub(crate) fn visible_needs_you_rows(&self) -> Option<Vec<&NeedsYouRow>> {
        match &self.needs_you {
            ProjectHomeSection::Ready(needs_you) => Some(
                needs_you
                    .rows
                    .iter()
                    .filter(|row| !self.snoozed.contains(&row.decision.request.id))
                    .collect(),
            ),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
        }
    }

    pub(crate) fn exact_visible_needs_you_count(&self) -> Option<usize> {
        match &self.needs_you {
            ProjectHomeSection::Ready(needs_you) if needs_you.next.is_none() => {
                self.visible_needs_you_rows().map(|rows| rows.len())
            }
            ProjectHomeSection::Loading
            | ProjectHomeSection::Failed(_)
            | ProjectHomeSection::Ready(_) => None,
        }
    }

    pub(crate) fn selectable_rows(&self) -> Vec<ProjectHomeRow> {
        self.visible_needs_you_rows()
            .unwrap_or_default()
            .into_iter()
            .take(if self.needs_you_expanded {
                usize::MAX
            } else {
                NEEDS_YOU_PREVIEW_COUNT
            })
            .map(|row| ProjectHomeRow::NeedsYou(row.decision.request.id))
            .collect()
    }

    pub(crate) fn move_selected_row(&mut self, delta: i8) -> Option<ProjectHomeRow> {
        let rows = self.selectable_rows();
        let current = self
            .selected_row
            .and_then(|selected| rows.iter().position(|row| *row == selected));
        let index = crate::list_nav::step_clamped(current, rows.len(), isize::from(delta))?;
        let selected = rows[index];
        self.selected_row = Some(selected);
        Some(selected)
    }

    pub(crate) fn toggle_needs_you_expanded(&mut self) {
        self.needs_you_expanded = !self.needs_you_expanded;
        if !self.needs_you_expanded
            && let Some(ProjectHomeRow::NeedsYou(selected)) = self.selected_row
            && !self
                .selectable_rows()
                .contains(&ProjectHomeRow::NeedsYou(selected))
        {
            self.selected_row = None;
        }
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

    pub(crate) fn record_restored_lead(
        &mut self,
        designation: ProjectLeadDesignation,
        cursor: Option<hull_core::EventCursor>,
    ) {
        self.lead_cursor = cursor;
        self.lead_designation = ProjectHomeSection::Ready(designation);
        self.lead_restore = ProjectLeadRestoreState::Idle;
    }

    pub(crate) fn begin_root_recovery(&mut self) -> bool {
        if self.root_recovery_issue.is_none()
            || self.root_recovery_feedback == ProjectRootRecoveryFeedback::Checking
        {
            return false;
        }
        self.root_recovery_feedback = ProjectRootRecoveryFeedback::Checking;
        true
    }

    pub(crate) fn finish_root_recovery(&mut self, outcome: ProjectRootRecoveryOutcome) {
        if matches!(outcome, ProjectRootRecoveryOutcome::Recovered) {
            self.root_recovery_issue = None;
            self.root_recovery_path = None;
        }
        self.root_recovery_feedback = match outcome {
            ProjectRootRecoveryOutcome::Recovered => ProjectRootRecoveryFeedback::Idle,
            ProjectRootRecoveryOutcome::StillMissing => {
                self.root_recovery_issue = Some(ProjectRecoveryIssue::MissingRoot);
                ProjectRootRecoveryFeedback::StillMissing
            }
            ProjectRootRecoveryOutcome::StillUnavailable => {
                self.root_recovery_issue = Some(ProjectRecoveryIssue::RootUnavailable);
                ProjectRootRecoveryFeedback::StillUnavailable
            }
            ProjectRootRecoveryOutcome::CouldNotCheck => ProjectRootRecoveryFeedback::CouldNotCheck,
            ProjectRootRecoveryOutcome::CouldNotFinishRecovery => {
                ProjectRootRecoveryFeedback::CouldNotFinishRecovery
            }
        };
    }

    /// Applies independent home sections without allowing an older load to replace a newer
    /// seats/cost projection supplied by the live project-event consumer. Results for a stale
    /// selection token are ignored, and independent sections retain their own failure state.
    pub(crate) fn apply_sections(
        &mut self,
        outcome: ProjectHomeLoadOutcome,
        apply_seat_view: bool,
    ) -> bool {
        if outcome.selection != self.selection {
            return false;
        }

        let snapshot_cursor = home_outcome_cursor(&outcome);
        let metadata_cursor = outcome
            .roster
            .as_ref()
            .ok()
            .filter(|roster| roster.project.id == outcome.selection.project())
            .map(|roster| roster.cursor)
            .or(snapshot_cursor);
        self.apply_section_data(outcome, apply_seat_view, metadata_cursor, snapshot_cursor)
    }

    /// Applies selected-project event sections with their own cursors. The caller separately
    /// decides whether the seat snapshot is current enough to replace the seat projection.
    pub(crate) fn apply_event_sections(
        &mut self,
        outcome: &ProjectHomeLoadOutcome,
        apply_seat_view: bool,
    ) -> bool {
        if outcome.selection.project() != self.project {
            return false;
        }

        let snapshot_cursor = home_outcome_cursor(outcome);
        let metadata_cursor = outcome
            .roster
            .as_ref()
            .ok()
            .filter(|roster| roster.project.id == outcome.selection.project())
            .map(|roster| roster.cursor)
            .or(snapshot_cursor);
        self.apply_section_data(
            outcome.clone(),
            apply_seat_view,
            metadata_cursor,
            snapshot_cursor,
        )
    }

    fn apply_section_data(
        &mut self,
        outcome: ProjectHomeLoadOutcome,
        apply_seat_view: bool,
        metadata_cursor: Option<hull_core::EventCursor>,
        snapshot_cursor: Option<hull_core::EventCursor>,
    ) -> bool {
        let apply_metadata = home_seat_snapshot_is_current(metadata_cursor, self.metadata_cursor);
        if apply_metadata {
            root_recovery::apply(self, &outcome);
        }
        let ProjectHomeLoadOutcome {
            roster,
            seat_view,
            mission_tree,
            active_work,
            completed_work: _,
            lead_designation,
            needs_you,
            folder_issue: _,
            folder_health_confirmed: _,
            recovery_issue,
            mcp_failures,
            observed_at,
            ..
        } = outcome;
        if let Some(failures) = mcp_failures {
            self.mcp_failures = failures;
        }
        let apply_lead_designation =
            home_seat_snapshot_is_current(snapshot_cursor, self.lead_cursor);
        let apply_mission_tree = match &mission_tree {
            Ok(snapshot) if snapshot.project == self.project => {
                home_seat_snapshot_is_current(Some(snapshot.cursor), self.mission_tree_cursor)
            }
            Ok(_) => true,
            Err(_) => self.mission_tree_cursor.is_none(),
        };
        let apply_active_work_work = match &active_work {
            Ok(snapshot) if snapshot.project == self.project => {
                projection_cursor_is_current(snapshot.work_cursor, self.active_work_cursor)
            }
            Ok(_) | Err(_) => self.active_work_cursor.is_none(),
        };
        let apply_active_work_seats = match &active_work {
            Ok(snapshot) if snapshot.project == self.project => {
                active_work_seat_snapshot_is_current(
                    &snapshot.seat_snapshot,
                    self.active_work_seat_freshness,
                )
            }
            Ok(_) | Err(_) => false,
        };
        let mut roster_context =
            self.apply_roster_projection(roster, apply_metadata, metadata_cursor);
        if apply_seat_view {
            self.apply_seat_view_projection(seat_view, &mut roster_context);
        }

        if apply_mission_tree {
            self.mission_tree = match mission_tree {
                Ok(snapshot) if snapshot.project == self.project => {
                    self.mission_tree_cursor = Some(snapshot.cursor);
                    ProjectHomeSection::Ready(snapshot)
                }
                Ok(_) => ProjectHomeSection::Failed(ProjectLoadError::Busy),
                Err(error) => ProjectHomeSection::Failed(error),
            };
        }

        self.apply_active_work_projection(
            active_work,
            apply_active_work_work,
            apply_active_work_seats,
        );
        if apply_active_work_work {
            self.recovery_issue = recovery_issue;
        }

        if apply_lead_designation {
            match lead_designation {
                Ok(designation) => {
                    self.lead_cursor = snapshot_cursor;
                    self.lead_designation = ProjectHomeSection::Ready(designation);
                }
                Err(error) if self.lead_cursor.is_none() => {
                    self.lead_designation = ProjectHomeSection::Failed(error);
                }
                Err(_) => {}
            }
        }

        self.apply_needs_you(
            needs_you,
            observed_at,
            &roster_context.requester_names,
            snapshot_cursor,
        );
        true
    }

    fn apply_active_work_projection(
        &mut self,
        active_work: Result<ProjectActiveWorkSnapshot, ProjectLoadError>,
        apply_work: bool,
        apply_seats: bool,
    ) {
        let mut incoming = match active_work {
            Ok(snapshot) if snapshot.project == self.project => snapshot,
            Ok(_) if apply_work => {
                self.active_work = ProjectHomeSection::Failed(ProjectLoadError::Busy);
                return;
            }
            Err(error) if apply_work => {
                self.active_work = ProjectHomeSection::Failed(error);
                return;
            }
            Ok(_) | Err(_) => return,
        };

        let current = match &self.active_work {
            ProjectHomeSection::Ready(snapshot) => Some(snapshot.clone()),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
        };

        if apply_work {
            if apply_seats {
                self.active_work_seat_freshness =
                    active_work_seat_freshness(&incoming.seat_snapshot);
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
            self.active_work_cursor = Some(incoming.work_cursor);
            self.active_work = ProjectHomeSection::Ready(incoming);
        } else if apply_seats {
            if let Some(mut current) = current {
                update_active_work_seat_facts(&mut current, &incoming);
                self.active_work = ProjectHomeSection::Ready(current);
            }
            self.active_work_seat_freshness = active_work_seat_freshness(&incoming.seat_snapshot);
        }
    }

    fn apply_roster_projection(
        &mut self,
        roster: Result<hull_core::ProjectRoster, ProjectLoadError>,
        apply_metadata: bool,
        metadata_cursor: Option<hull_core::EventCursor>,
    ) -> SeatRosterContext {
        let mut context = SeatRosterContext {
            roles: HashMap::new(),
            pods: HashMap::new(),
            requester_names: HashMap::new(),
        };
        if apply_metadata {
            if let Ok(roster) = &roster {
                for seat in &roster.seats {
                    context.roles.insert(seat.id, seat.role.clone());
                    context.pods.insert(seat.id, seat.pod);
                    context.requester_names.insert(seat.id, seat.name.clone());
                }
            }
            self.metadata = match roster {
                Ok(roster) => {
                    self.pods = ProjectHomeSection::Ready(roster.pods);
                    ProjectHomeSection::Ready(roster.project)
                }
                Err(error) => {
                    self.pods = ProjectHomeSection::Failed(error.clone());
                    ProjectHomeSection::Failed(error)
                }
            };
            self.metadata_cursor = metadata_cursor;
        } else if let ProjectHomeSection::Ready(seats) = &self.seats {
            for seat in seats {
                if let Some(role) = &seat.role {
                    context.roles.insert(seat.view.seat, role.clone());
                }
                context.pods.insert(seat.view.seat, seat.pod);
                context
                    .requester_names
                    .entry(seat.view.seat)
                    .or_insert_with(|| seat.view.display_name.clone());
            }
        }
        context
    }

    fn apply_seat_view_projection(
        &mut self,
        seat_view: Result<SeatViewSnapshot, ProjectLoadError>,
        roster_context: &mut SeatRosterContext,
    ) {
        self.seats = match seat_view {
            Ok(snapshot) if snapshot.availability == Ok(()) => {
                self.cost = ProjectCostSummary::from_snapshot(&snapshot);
                for seat in &snapshot.seats {
                    roster_context
                        .requester_names
                        .entry(seat.seat)
                        .or_insert_with(|| seat.display_name.clone());
                }
                ProjectHomeSection::Ready(
                    snapshot
                        .seats
                        .into_iter()
                        .map(|view| ProjectHomeSeat {
                            role: roster_context.roles.get(&view.seat).cloned(),
                            pod: roster_context.pods.get(&view.seat).copied().flatten(),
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
        needs_you: Result<hull_runtime::DecisionInboxPage, ProjectLoadError>,
        observed_at: hull_core::Timestamp,
        requester_names: &HashMap<SeatId, String>,
        snapshot_cursor: Option<hull_core::EventCursor>,
    ) {
        let cursor = snapshot_cursor;
        if !home_seat_snapshot_is_current(cursor, self.needs_you_cursor) {
            return;
        }
        self.needs_you = match needs_you {
            Ok(page) => ProjectHomeSection::Ready(NeedsYouSection {
                rows: page
                    .decisions
                    .into_iter()
                    .filter(|decision| decision.request.scope.project() == self.project)
                    .map(|decision| {
                        let requester = decision.request.origin.requester;
                        let waiting_seconds = observed_at
                            .as_utc()
                            .duration_since(decision.request.created_at.as_utc())
                            .as_secs()
                            .max(0);
                        NeedsYouRow {
                            decision,
                            requester_name: requester_names.get(&requester).cloned(),
                            waiting_seconds,
                        }
                    })
                    .collect(),
                next: page.next_after_id,
            }),
            Err(error) => ProjectHomeSection::Failed(error),
        };
        self.needs_you_cursor = cursor;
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
        let pods = match &self.seats {
            ProjectHomeSection::Ready(seats) => seats
                .iter()
                .filter_map(|seat| seat.pod.map(|pod| (seat.view.seat, pod)))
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
                    pod: pods.get(&view.seat).copied(),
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
