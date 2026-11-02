//! Data model for the project home screen. Rendering and shell navigation remain shell-owned.

mod root_recovery;

use crate::shell::runtime_data::{
    ProjectHomeLoadOutcome, ProjectHomeTodo, ProjectLoadError, ProjectRecoveryIssue,
    ProjectRootRecoveryOutcome, ProjectSelection,
};
use hull_core::{
    CostAmount, DecisionSnapshot, PodId, ProjectId, SeatId, SeatUsage, SeatView, SeatViewSnapshot,
    UsageCoverage, UsageStatus, ViewAvailability,
};
use hull_runtime::{ActiveWorkSeatFreshness, ProjectActiveWorkSnapshot, ProjectLeadDesignation};
use hull_runtime::{
    PodRecord, ProjectMissionSnapshot, ProjectRecentlyDoneItem, ProjectRecentlyDoneSnapshot,
    ProjectRecord, WorkSnapshot,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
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

#[derive(Clone, Debug)]
pub(crate) struct NeedsYouSection {
    pub rows: Vec<NeedsYouRow>,
    /// Present when the bounded first page has more rows. Counts must not infer an exact total.
    pub next: Option<hull_runtime::DecisionInboxCursor>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectCostCoverage {
    Complete,
    Partial,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProjectCostSummary {
    pub coverage: ProjectCostCoverage,
    /// Known totals by currency. Empty amounts do not imply zero when coverage is unknown.
    pub amounts: Vec<CostAmount>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MissionUsageSummary {
    pub cost_line: String,
    pub token_line: String,
}

impl MissionUsageSummary {
    pub(crate) fn compact_line(&self) -> String {
        format!("{} · {}", self.cost_line, self.token_line)
    }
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

pub(crate) fn mission_usage_summary(usage: &SeatUsage) -> MissionUsageSummary {
    let estimated = usage.status == UsageStatus::Estimated;
    let status_unknown = usage.status == UsageStatus::Unknown;
    let cost_line = if usage.costs.is_empty() {
        "Cost unknown".to_owned()
    } else {
        let amounts = usage
            .costs
            .iter()
            .map(mission_cost_amount_label)
            .collect::<Vec<_>>()
            .join(" · ");
        let prefix = match (usage.cost_coverage, estimated) {
            (UsageCoverage::Complete, true) => "est. ",
            (UsageCoverage::Complete, false) => "",
            (_, true) => "Recorded est. ",
            (_, false) => "Recorded ",
        };
        let suffix = mission_usage_coverage_suffix(usage.cost_coverage, status_unknown);
        format!("Cost {prefix}{amounts}{suffix}")
    };

    let token_line = match (usage.token_coverage, usage.tokens) {
        (UsageCoverage::Unknown, _) | (_, None) => "Tokens unknown".to_owned(),
        (coverage, Some(tokens)) => {
            let prefix = match (coverage, estimated) {
                (UsageCoverage::Complete, true) => "est. ",
                (UsageCoverage::Complete, false) => "",
                (_, true) => "Recorded est. ",
                (_, false) => "Recorded ",
            };
            let suffix = mission_usage_coverage_suffix(coverage, status_unknown);
            match usage.total_tokens {
                Some(total) => format!("Tokens {prefix}{total}{suffix}"),
                None => match tokens.input.checked_add(tokens.output) {
                    Some(subtotal) => format!(
                        "Input/output tokens {prefix}{subtotal} (total including cache unknown){suffix}"
                    ),
                    None => "Tokens unknown".to_owned(),
                },
            }
        }
    };

    MissionUsageSummary {
        cost_line,
        token_line,
    }
}

fn mission_usage_coverage_suffix(coverage: UsageCoverage, status_unknown: bool) -> String {
    let coverage_label = match coverage {
        UsageCoverage::Complete => None,
        UsageCoverage::Partial => Some("partial"),
        UsageCoverage::Unknown => Some("coverage unknown"),
    };
    match (coverage_label, status_unknown) {
        (Some(label), true) => format!(" ({label}, status unknown)"),
        (Some(label), false) => format!(" ({label})"),
        (None, true) => " (status unknown)".to_owned(),
        (None, false) => String::new(),
    }
}

fn mission_cost_amount_label(amount: &CostAmount) -> String {
    let major = amount.micros / 1_000_000;
    let fraction = amount.micros % 1_000_000;
    let mut fractional_digits = format!("{fraction:06}");
    while fractional_digits.ends_with('0') && fractional_digits.len() > 2 {
        fractional_digits.pop();
    }
    let amount_label = format!("{major}.{fractional_digits}");
    match amount.currency.as_str() {
        "USD" => format!("${amount_label} USD"),
        "EUR" => format!("€{amount_label} EUR"),
        "GBP" => format!("£{amount_label} GBP"),
        "JPY" if fraction == 0 => format!("¥{major} JPY"),
        "JPY" => format!("JPY {amount_label}"),
        currency => format!("{currency} {amount_label}"),
    }
}

impl ProjectCostSummary {
    fn unknown() -> Self {
        Self {
            coverage: ProjectCostCoverage::Unknown,
            amounts: Vec::new(),
        }
    }

    fn from_snapshot(snapshot: &SeatViewSnapshot) -> Self {
        if snapshot.availability != ViewAvailability::Available(()) {
            return Self::unknown();
        }

        let mut coverage = ProjectCostCoverage::Complete;
        let mut has_incomplete_usage = false;
        let mut totals = BTreeMap::<String, CostAmount>::new();
        for seat in &snapshot.seats {
            let ViewAvailability::Available(usage) = &seat.usage else {
                has_incomplete_usage = true;
                continue;
            };
            match usage.cost_coverage {
                UsageCoverage::Unknown => {
                    has_incomplete_usage = true;
                    continue;
                }
                UsageCoverage::Partial => coverage = ProjectCostCoverage::Partial,
                UsageCoverage::Complete => {}
            }
            for cost in &usage.costs {
                let key = cost.currency.as_str().to_owned();
                if let Some(total) = totals.get_mut(&key) {
                    let Some(sum) = total.micros.checked_add(cost.micros) else {
                        return Self::unknown();
                    };
                    total.micros = sum;
                } else {
                    totals.insert(key, cost.clone());
                }
            }
        }
        if has_incomplete_usage {
            coverage = if totals.is_empty() {
                ProjectCostCoverage::Unknown
            } else {
                ProjectCostCoverage::Partial
            };
        }
        Self {
            coverage,
            amounts: totals.into_values().collect(),
        }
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
    pub folder_issue: Option<ProjectRecoveryIssue>,
    pub recovery_issue: Option<ProjectRecoveryIssue>,
    pub root_recovery_issue: Option<ProjectRecoveryIssue>,
    pub root_recovery_path: Option<PathBuf>,
    pub root_recovery_feedback: ProjectRootRecoveryFeedback,
    pub legacy_rootless_fallback_path: Option<PathBuf>,
    pub lead_designation: ProjectHomeSection<ProjectLeadDesignation>,
    pub lead_restore: ProjectLeadRestoreState,
    pub seats: ProjectHomeSection<Vec<ProjectHomeSeat>>,
    pub todo_plans: ProjectHomeSection<Vec<ProjectHomeTodo>>,
    pub needs_you: ProjectHomeSection<NeedsYouSection>,
    pub recently_done: ProjectHomeSection<ProjectRecentlyDoneSnapshot>,
    pub recently_done_expanded: Option<bool>,
    pub opened_recently_done: Option<ProjectRecentlyDoneItem>,
    pub opened_recently_done_index: usize,
    pub recently_done_detail: Option<ProjectHomeSection<WorkSnapshot>>,
    pub recently_done_detail_refreshing: bool,
    pub cost: ProjectCostSummary,
    pub mission_usage: ProjectHomeSection<SeatUsage>,
    pub mission_usage_mission: Option<hull_core::MissionId>,
    mission_usage_generation: u64,
    pub snoozed: HashSet<hull_core::DecisionId>,
    metadata_cursor: Option<hull_core::EventCursor>,
    lead_cursor: Option<hull_core::EventCursor>,
    mission_tree_cursor: Option<hull_core::EventCursor>,
    active_work_cursor: Option<hull_core::EventCursor>,
    active_work_seat_freshness: Option<ActiveWorkSeatFreshness>,
    todo_plans_cursor: Option<hull_core::EventCursor>,
    needs_you_cursor: Option<hull_core::EventCursor>,
    recently_done_cursor: Option<hull_core::EventCursor>,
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
            folder_issue: None,
            recovery_issue: None,
            root_recovery_issue: None,
            root_recovery_path: None,
            root_recovery_feedback: ProjectRootRecoveryFeedback::Idle,
            legacy_rootless_fallback_path: None,
            lead_designation: ProjectHomeSection::Loading,
            lead_restore: ProjectLeadRestoreState::Idle,
            seats: ProjectHomeSection::Loading,
            todo_plans: ProjectHomeSection::Loading,
            needs_you: ProjectHomeSection::Loading,
            recently_done: ProjectHomeSection::Loading,
            recently_done_expanded: None,
            opened_recently_done: None,
            opened_recently_done_index: 0,
            recently_done_detail: None,
            recently_done_detail_refreshing: false,
            cost: ProjectCostSummary::unknown(),
            mission_usage: ProjectHomeSection::Loading,
            mission_usage_mission: None,
            mission_usage_generation: 0,
            snoozed: HashSet::new(),
            metadata_cursor: None,
            lead_cursor: None,
            mission_tree_cursor: None,
            active_work_cursor: None,
            active_work_seat_freshness: None,
            todo_plans_cursor: None,
            needs_you_cursor: None,
            recently_done_cursor: None,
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
        result: Result<SeatUsage, ProjectLoadError>,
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

    pub(crate) fn apply_recently_done(
        &mut self,
        result: Result<ProjectRecentlyDoneSnapshot, ProjectLoadError>,
    ) -> bool {
        let may_apply = match &result {
            Ok(snapshot) if snapshot.project == self.project => {
                projection_cursor_is_current(snapshot.work_cursor, self.recently_done_cursor)
            }
            Ok(_) | Err(_) => self.recently_done_cursor.is_none(),
        };
        if !may_apply {
            return false;
        }

        self.recently_done = match result {
            Ok(snapshot) if snapshot.project == self.project => {
                self.recently_done_cursor = Some(snapshot.work_cursor);
                ProjectHomeSection::Ready(snapshot)
            }
            Ok(_) => ProjectHomeSection::Failed(ProjectLoadError::Busy),
            Err(error) => ProjectHomeSection::Failed(error),
        };
        true
    }

    pub(crate) fn recently_done_detail_needs_refresh(&self) -> bool {
        let Some(opened) = &self.opened_recently_done else {
            return false;
        };
        let ProjectHomeSection::Ready(snapshot) = &self.recently_done else {
            return false;
        };
        if snapshot.project != self.project {
            return false;
        }
        snapshot.items.iter().find(|item| item.task == opened.task) != Some(opened)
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
        if outcome == ProjectRootRecoveryOutcome::Recovered {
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
            lead_designation,
            needs_you,
            todo_plans,
            recently_done,
            folder_issue: _,
            folder_health_confirmed: _,
            recovery_issue,
            observed_at,
            ..
        } = outcome;
        let apply_todo_plans =
            home_seat_snapshot_is_current(snapshot_cursor, self.todo_plans_cursor);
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

        if apply_todo_plans {
            self.todo_plans = match todo_plans {
                Ok(plans) => ProjectHomeSection::Ready(plans),
                Err(error) => ProjectHomeSection::Failed(error),
            };
            self.todo_plans_cursor = snapshot_cursor;
        }

        self.apply_needs_you(
            needs_you,
            observed_at,
            &roster_context.requester_names,
            snapshot_cursor,
        );
        self.apply_recently_done(recently_done);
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
                    item.observed_active_seat_ids = ViewAvailability::Unknown;
                    item.observed_active_seat_ids_coverage = ViewAvailability::Unknown;
                    item.recorded_running_seat_ids = ViewAvailability::Unknown;
                    item.recorded_running_seat_ids_coverage = ViewAvailability::Unknown;
                }
                if let Some(freshness) = self.active_work_seat_freshness {
                    incoming.seat_snapshot = ViewAvailability::Available(freshness);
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
        roster: Result<hull_runtime::ProjectRoster, ProjectLoadError>,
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
            Ok(snapshot) if snapshot.availability == ViewAvailability::Available(()) => {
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
                self.cost = ProjectCostSummary::unknown();
                ProjectHomeSection::Failed(ProjectLoadError::from(
                    hull_runtime::RuntimeError::InvalidProjectCommand,
                ))
            }
            Err(error) => {
                self.cost = ProjectCostSummary::unknown();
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
        let cursor = needs_you
            .as_ref()
            .ok()
            .map_or(snapshot_cursor, |page| Some(page.high_water));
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
                            .signed_duration_since(decision.request.created_at.as_utc())
                            .num_seconds()
                            .max(0);
                        NeedsYouRow {
                            decision,
                            requester_name: requester_names.get(&requester).cloned(),
                            waiting_seconds,
                        }
                    })
                    .collect(),
                next: page.next,
            }),
            Err(error) => ProjectHomeSection::Failed(error),
        };
        self.needs_you_cursor = cursor;
    }

    /// Update the seat and cost sections from the event consumer's coherent snapshot while
    /// preserving roster roles and the independent project-home sections.
    pub(crate) fn apply_seat_snapshot(&mut self, snapshot: &SeatViewSnapshot) -> bool {
        if snapshot.project != self.project
            || snapshot.availability != ViewAvailability::Available(())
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
            ProjectHomeSection::Ready(project) => project.root.as_deref(),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
        }
    }

    pub(crate) fn has_visible_project_identity(&self) -> bool {
        let ProjectHomeSection::Ready(project) = &self.metadata else {
            return false;
        };
        if project.id != self.project || project.name.trim().is_empty() {
            return false;
        }
        matches!(
            &self.seats,
            ProjectHomeSection::Ready(seats)
                if seats.iter().any(|seat| {
                    seat.view.project == self.project && !seat.view.display_name.trim().is_empty()
                })
        )
    }
}

fn active_work_seat_snapshot_is_current(
    candidate: &ViewAvailability<ActiveWorkSeatFreshness>,
    latest: Option<ActiveWorkSeatFreshness>,
) -> bool {
    match candidate {
        ViewAvailability::Available(candidate) => {
            latest.is_none_or(|latest| candidate.cursor >= latest.cursor)
        }
        ViewAvailability::Unknown
        | ViewAvailability::Unavailable
        | ViewAvailability::Unsupported => latest.is_none(),
    }
}

fn active_work_seat_freshness(
    availability: &ViewAvailability<ActiveWorkSeatFreshness>,
) -> Option<ActiveWorkSeatFreshness> {
    match availability {
        ViewAvailability::Available(freshness) => Some(*freshness),
        ViewAvailability::Unknown
        | ViewAvailability::Unavailable
        | ViewAvailability::Unsupported => None,
    }
}

fn carry_active_work_seat_facts(
    incoming: &mut ProjectActiveWorkSnapshot,
    current: &ProjectActiveWorkSnapshot,
) {
    for item in &mut incoming.items {
        let current_item = current
            .items
            .iter()
            .find(|current_item| current_item.task == item.task);
        item.observed_active_seat_ids = current_item.map_or(ViewAvailability::Unknown, |current| {
            current.observed_active_seat_ids.clone()
        });
        item.observed_active_seat_ids_coverage = current_item
            .map_or(ViewAvailability::Unknown, |current| {
                current.observed_active_seat_ids_coverage.clone()
            });
        item.recorded_running_seat_ids = current_item
            .map_or(ViewAvailability::Unknown, |current| {
                current.recorded_running_seat_ids.clone()
            });
        item.recorded_running_seat_ids_coverage = current_item
            .map_or(ViewAvailability::Unknown, |current| {
                current.recorded_running_seat_ids_coverage.clone()
            });
    }
    incoming.seat_snapshot = current.seat_snapshot.clone();
}

fn update_active_work_seat_facts(
    current: &mut ProjectActiveWorkSnapshot,
    incoming: &ProjectActiveWorkSnapshot,
) {
    for item in &mut current.items {
        let incoming_item = incoming
            .items
            .iter()
            .find(|incoming_item| incoming_item.task == item.task);
        item.observed_active_seat_ids = incoming_item
            .map_or(ViewAvailability::Unknown, |incoming| {
                incoming.observed_active_seat_ids.clone()
            });
        item.observed_active_seat_ids_coverage = incoming_item
            .map_or(ViewAvailability::Unknown, |incoming| {
                incoming.observed_active_seat_ids_coverage.clone()
            });
        item.recorded_running_seat_ids = incoming_item
            .map_or(ViewAvailability::Unknown, |incoming| {
                incoming.recorded_running_seat_ids.clone()
            });
        item.recorded_running_seat_ids_coverage = incoming_item
            .map_or(ViewAvailability::Unknown, |incoming| {
                incoming.recorded_running_seat_ids_coverage.clone()
            });
    }
    current.seat_snapshot = incoming.seat_snapshot.clone();
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{SeatUsage, UsageStatus};

    #[test]
    fn scope_must_match_project_and_nested_mission_slice_ids() {
        let project = ProjectId::new();
        let other_project = ProjectId::new();
        let mission_id = hull_core::MissionId::new();
        let other_mission = hull_core::MissionId::new();
        let slice_id = hull_core::SliceId::new();
        let other_slice = hull_core::SliceId::new();
        let snapshot: ProjectMissionSnapshot = serde_json::from_value(serde_json::json!({
            "project": project.to_string(),
            "cursor": 0,
            "missions": [{
                "id": mission_id.to_string(),
                "name": "Mission label is not identity",
                "needs_you_count": 0,
                "slices": [{
                    "id": slice_id.to_string(),
                    "name": "Slice label is not identity",
                    "needs_you_count": 0
                }]
            }]
        }))
        .unwrap();

        assert!(scope_is_in_mission_snapshot(
            hull_core::Scope::new(project, Some(mission_id), None).unwrap(),
            &snapshot,
        ));
        assert!(scope_is_in_mission_snapshot(
            hull_core::Scope::new(project, Some(mission_id), Some(slice_id)).unwrap(),
            &snapshot,
        ));
        assert!(!scope_is_in_mission_snapshot(
            hull_core::Scope::new(other_project, Some(mission_id), None).unwrap(),
            &snapshot,
        ));
        assert!(!scope_is_in_mission_snapshot(
            hull_core::Scope::new(project, Some(other_mission), None).unwrap(),
            &snapshot,
        ));
        assert!(!scope_is_in_mission_snapshot(
            hull_core::Scope::new(project, Some(mission_id), Some(other_slice)).unwrap(),
            &snapshot,
        ));
    }

    #[test]
    fn project_home_ignores_loads_from_a_different_scope() {
        let project = ProjectId::new();
        let mission = hull_core::MissionId::new();
        let scope = hull_core::Scope::new(project, Some(mission), None).unwrap();
        let scoped =
            ProjectSelection::new_with_scope(project, Some(scope), hull_core::CommandId::new());
        let earlier_project_home = ProjectSelection::new(project, hull_core::CommandId::new());
        let stale = home_outcome(
            earlier_project_home,
            snapshot(project, hull_core::EventCursor::ZERO, Vec::new()),
            Ok(Vec::new()),
        );
        let mut home = ProjectHomeModel::new(scoped, "Project");

        assert!(!home.apply_sections(stale, true));
        assert!(matches!(home.mission_tree, ProjectHomeSection::Loading));
    }

    #[test]
    fn unknown_root_check_keeps_warning_and_confirmed_health_clears_it() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Project");
        home.root_recovery_issue = Some(ProjectRecoveryIssue::MissingRoot);
        home.root_recovery_path = Some(std::path::PathBuf::from("/original/project"));
        home.root_recovery_feedback = ProjectRootRecoveryFeedback::StillMissing;

        let failed = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::ZERO, Vec::new()),
            Ok(Vec::new()),
        );
        assert!(home.apply_sections(failed, true));
        assert_eq!(
            home.root_recovery_issue,
            Some(ProjectRecoveryIssue::MissingRoot)
        );
        assert_eq!(
            home.root_recovery_feedback,
            ProjectRootRecoveryFeedback::StillMissing
        );
        assert_eq!(
            home.root_recovery_path.as_deref(),
            Some(std::path::Path::new("/original/project"))
        );

        let mut unknown = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::ZERO, Vec::new()),
            Ok(Vec::new()),
        );
        let mut roster = project_roster(project, "Project", 0);
        roster.project.root = Some(std::path::PathBuf::from("/original/project"));
        unknown.roster = Ok(roster);
        unknown.folder_health_confirmed = false;
        assert!(home.apply_sections(unknown, true));
        assert_eq!(
            home.root_recovery_issue,
            Some(ProjectRecoveryIssue::MissingRoot)
        );

        let mut confirmed = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::ZERO, Vec::new()),
            Ok(Vec::new()),
        );
        let mut roster = project_roster(project, "Project", 0);
        roster.project.root = Some(std::path::PathBuf::from("/original/project"));
        confirmed.roster = Ok(roster);
        confirmed.folder_health_confirmed = true;
        assert!(home.apply_sections(confirmed, true));
        assert_eq!(home.root_recovery_issue, None);
        assert_eq!(home.root_recovery_path, None);
        assert_eq!(
            home.root_recovery_feedback,
            ProjectRootRecoveryFeedback::Idle
        );
    }

    #[test]
    fn confirmed_root_recovery_clears_issue_and_path() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Project");
        home.root_recovery_issue = Some(ProjectRecoveryIssue::MissingRoot);
        home.root_recovery_path = Some(std::path::PathBuf::from("/restored/project"));
        home.root_recovery_feedback = ProjectRootRecoveryFeedback::Checking;

        home.finish_root_recovery(ProjectRootRecoveryOutcome::Recovered);

        assert_eq!(home.root_recovery_issue, None);
        assert_eq!(home.root_recovery_path, None);
        assert_eq!(
            home.root_recovery_feedback,
            ProjectRootRecoveryFeedback::Idle
        );
    }

    #[test]
    fn scheduler_pause_does_not_create_a_folder_health_warning() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Project");
        let mut outcome = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::ZERO, Vec::new()),
            Ok(Vec::new()),
        );
        let mut roster = project_roster(project, "Project", 1);
        roster.project.root = Some(std::path::PathBuf::from("/restored/project"));
        outcome.roster = Ok(roster);
        outcome.folder_health_confirmed = true;
        outcome.recovery_issue = Some(ProjectRecoveryIssue::MissingRoot);

        assert!(home.apply_sections(outcome, true));
        assert_eq!(home.folder_issue, None);
        assert_eq!(home.root_recovery_issue, None);
        assert_eq!(home.recovery_issue, Some(ProjectRecoveryIssue::MissingRoot));
    }

    #[test]
    fn healthy_reload_does_not_hide_notice_while_recovery_is_running() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Project");
        home.root_recovery_issue = Some(ProjectRecoveryIssue::MissingRoot);
        home.root_recovery_path = Some(std::path::PathBuf::from("/original/project"));
        assert!(home.begin_root_recovery());

        let mut outcome = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::ZERO, Vec::new()),
            Ok(Vec::new()),
        );
        let mut roster = project_roster(project, "Project", 1);
        roster.project.root = Some(std::path::PathBuf::from("/original/project"));
        outcome.roster = Ok(roster);
        outcome.folder_health_confirmed = true;

        assert!(home.apply_sections(outcome, true));
        assert_eq!(
            home.root_recovery_issue,
            Some(ProjectRecoveryIssue::MissingRoot)
        );
        assert_eq!(
            home.root_recovery_feedback,
            ProjectRootRecoveryFeedback::Checking
        );
    }

    #[test]
    fn healthy_reload_does_not_hide_notice_when_context_recovery_failed() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Project");
        home.root_recovery_issue = Some(ProjectRecoveryIssue::MissingRoot);
        home.root_recovery_path = Some(std::path::PathBuf::from("/original/project"));
        home.root_recovery_feedback = ProjectRootRecoveryFeedback::CouldNotFinishRecovery;

        let mut outcome = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::ZERO, Vec::new()),
            Ok(Vec::new()),
        );
        let mut roster = project_roster(project, "Project", 1);
        roster.project.root = Some(std::path::PathBuf::from("/original/project"));
        outcome.roster = Ok(roster);
        outcome.folder_health_confirmed = true;

        assert!(home.apply_sections(outcome, true));
        assert_eq!(
            home.root_recovery_issue,
            Some(ProjectRecoveryIssue::MissingRoot)
        );
        assert_eq!(
            home.root_recovery_feedback,
            ProjectRootRecoveryFeedback::CouldNotFinishRecovery
        );
    }

    #[test]
    fn snoozed_decisions_are_removed_from_the_shared_needs_you_projection() {
        let (first, _) = crate::decisions::tests::fixture();
        let mut second = first.clone();
        second.request.id = hull_core::DecisionId::new();
        let first_id = first.request.id;
        let selection =
            ProjectSelection::new(first.request.scope.project(), hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Project");
        home.needs_you = ProjectHomeSection::Ready(NeedsYouSection {
            rows: vec![
                NeedsYouRow {
                    decision: first,
                    requester_name: Some("Reviewer".to_owned()),
                    waiting_seconds: 60,
                },
                NeedsYouRow {
                    decision: second,
                    requester_name: Some("Designer".to_owned()),
                    waiting_seconds: 30,
                },
            ],
            next: None,
        });

        home.snoozed.insert(first_id);

        let visible = home.visible_needs_you_rows().expect("Needs you is loaded");
        assert_eq!(visible.len(), 1);
        assert_ne!(visible[0].decision.request.id, first_id);
    }

    #[test]
    fn snoozing_every_loaded_needs_you_row_keeps_the_partial_page_marker() {
        let (decision, _) = crate::decisions::tests::fixture();
        let decision_id = decision.request.id;
        let project = decision.request.scope.project();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Project");
        home.needs_you = ProjectHomeSection::Ready(NeedsYouSection {
            rows: vec![NeedsYouRow {
                decision,
                requester_name: Some("Reviewer".to_owned()),
                waiting_seconds: 60,
            }],
            next: Some(hull_runtime::DecisionInboxCursor {
                actor: hull_core::Actor::User,
                authorized_projects: vec![project],
                filter: hull_runtime::DecisionInboxFilter::WaitingOnYou,
                high_water: hull_core::EventCursor::ZERO,
                after: None,
            }),
        });
        home.snoozed.insert(decision_id);

        assert!(home.visible_needs_you_rows().unwrap().is_empty());
        let ProjectHomeSection::Ready(needs_you) = &home.needs_you else {
            panic!("Needs you page remains loaded");
        };
        assert!(needs_you.next.is_some());
    }

    fn snapshot(
        project: ProjectId,
        cursor: hull_core::EventCursor,
        usages: Vec<ViewAvailability<SeatUsage>>,
    ) -> SeatViewSnapshot {
        use hull_core::{
            DeliveryGuardState, DeliveryPolicy, ExecutionState, LastActivity, QuiescenceState,
            SeatAttention, SeatDeliveryControl, SeatLifecycleState, ViewAvailability,
        };
        SeatViewSnapshot {
            project,
            cursor,
            observed_at: hull_core::Timestamp::now(),
            availability: ViewAvailability::Available(()),
            seats: usages
                .into_iter()
                .enumerate()
                .map(|(index, usage)| SeatView {
                    project,
                    seat: SeatId::new(),
                    pod: ViewAvailability::Unknown,
                    generation: ViewAvailability::Unknown,
                    display_name: format!("Seat {index}"),
                    lifecycle: ViewAvailability::Available(SeatLifecycleState::Awake),
                    attention: SeatAttention::None,
                    current_task: ViewAvailability::Available(None),
                    current_run: ViewAvailability::Available(None),
                    route_label: ViewAvailability::Unknown,
                    last_activity: LastActivity::Unknown,
                    usage,
                    delivery: SeatDeliveryControl {
                        desired_policy: ViewAvailability::Available(DeliveryPolicy::Automatic),
                        effective_guard: DeliveryGuardState::Unknown,
                        execution: ExecutionState::Unknown,
                        quiescence: QuiescenceState::Unknown,
                        control_revision: ViewAvailability::Unknown,
                        held_delivery_count: ViewAvailability::Unknown,
                        reason: None,
                    },
                })
                .collect(),
        }
    }

    fn usage(coverage: UsageCoverage, costs: Vec<CostAmount>) -> ViewAvailability<SeatUsage> {
        ViewAvailability::Available(SeatUsage {
            status: UsageStatus::ProviderReported,
            token_coverage: UsageCoverage::Unknown,
            tokens: None,
            total_tokens: None,
            cost_coverage: coverage,
            costs,
            catalog_revisions: Vec::new(),
        })
    }

    fn cost(micros: u64, currency: &str) -> CostAmount {
        CostAmount {
            micros,
            currency: hull_core::CurrencyCode::new(currency).unwrap(),
        }
    }

    fn mission_usage(
        status: UsageStatus,
        cost_coverage: UsageCoverage,
        token_coverage: UsageCoverage,
        costs: Vec<CostAmount>,
        tokens: Option<hull_core::TokenUsage>,
    ) -> SeatUsage {
        SeatUsage {
            status,
            token_coverage,
            total_tokens: tokens
                .as_ref()
                .and_then(|tokens| tokens.input.checked_add(tokens.output)),
            tokens,
            cost_coverage,
            costs,
            catalog_revisions: Vec::new(),
        }
    }

    #[test]
    fn mission_usage_summary_distinguishes_unknown_from_reported_zero() {
        let unknown = mission_usage(
            UsageStatus::ProviderReported,
            UsageCoverage::Unknown,
            UsageCoverage::Unknown,
            Vec::new(),
            None,
        );
        let unknown_summary = mission_usage_summary(&unknown);
        assert_eq!(
            unknown_summary,
            MissionUsageSummary {
                cost_line: "Cost unknown".to_owned(),
                token_line: "Tokens unknown".to_owned(),
            }
        );
        assert_eq!(
            unknown_summary.compact_line(),
            "Cost unknown · Tokens unknown"
        );

        let zero = mission_usage(
            UsageStatus::ProviderReported,
            UsageCoverage::Complete,
            UsageCoverage::Complete,
            vec![cost(0, "USD")],
            Some(hull_core::TokenUsage::default()),
        );
        assert_eq!(
            mission_usage_summary(&zero),
            MissionUsageSummary {
                cost_line: "Cost $0.00 USD".to_owned(),
                token_line: "Tokens 0".to_owned(),
            }
        );

        let tokens_only_partial = mission_usage(
            UsageStatus::ProviderReported,
            UsageCoverage::Partial,
            UsageCoverage::Complete,
            Vec::new(),
            Some(hull_core::TokenUsage::default()),
        );
        assert_eq!(
            mission_usage_summary(&tokens_only_partial),
            MissionUsageSummary {
                cost_line: "Cost unknown".to_owned(),
                token_line: "Tokens 0".to_owned(),
            }
        );
    }

    #[test]
    fn mission_usage_summary_keeps_known_values_when_status_is_unknown() {
        let usage = mission_usage(
            UsageStatus::Unknown,
            UsageCoverage::Partial,
            UsageCoverage::Partial,
            vec![cost(250_000, "USD")],
            Some(hull_core::TokenUsage {
                input: 4,
                output: 6,
                ..Default::default()
            }),
        );

        assert_eq!(
            mission_usage_summary(&usage),
            MissionUsageSummary {
                cost_line: "Cost Recorded $0.25 USD (partial, status unknown)".to_owned(),
                token_line: "Tokens Recorded 10 (partial, status unknown)".to_owned(),
            }
        );

        let complete = mission_usage(
            UsageStatus::Unknown,
            UsageCoverage::Complete,
            UsageCoverage::Complete,
            vec![cost(15_000, "USD")],
            Some(hull_core::TokenUsage {
                input: 1,
                output: 2,
                ..Default::default()
            }),
        );
        assert_eq!(
            mission_usage_summary(&complete),
            MissionUsageSummary {
                cost_line: "Cost $0.015 USD (status unknown)".to_owned(),
                token_line: "Tokens 3 (status unknown)".to_owned(),
            }
        );
    }

    #[test]
    fn mission_usage_summary_uses_provider_total_and_labels_cache_ambiguity() {
        let mut usage = mission_usage(
            UsageStatus::ProviderReported,
            UsageCoverage::Complete,
            UsageCoverage::Complete,
            Vec::new(),
            Some(hull_core::TokenUsage {
                input: 12,
                output: 3,
                cache_read: Some(50),
                cache_write: Some(10),
                ..Default::default()
            }),
        );
        usage.total_tokens = Some(75);

        assert_eq!(mission_usage_summary(&usage).token_line, "Tokens 75");

        usage.total_tokens = None;
        assert_eq!(
            mission_usage_summary(&usage).token_line,
            "Input/output tokens 15 (total including cache unknown)"
        );
    }

    #[test]
    fn mission_cost_amount_label_preserves_micro_precision() {
        assert_eq!(mission_cost_amount_label(&cost(1, "USD")), "$0.000001 USD");
        assert_eq!(
            mission_cost_amount_label(&cost(4_999, "USD")),
            "$0.004999 USD"
        );
        assert_eq!(mission_cost_amount_label(&cost(5_000, "USD")), "$0.005 USD");
        assert_eq!(
            mission_cost_amount_label(&cost(9_999, "USD")),
            "$0.009999 USD"
        );
        assert_eq!(
            mission_cost_amount_label(&cost(15_000, "USD")),
            "$0.015 USD"
        );
        assert_eq!(
            mission_cost_amount_label(&cost(1_230_000, "USD")),
            "$1.23 USD"
        );
        assert_eq!(
            mission_cost_amount_label(&cost(12_000_000, "JPY")),
            "¥12 JPY"
        );
    }

    #[test]
    fn partial_mission_cost_preserves_exact_recorded_amount() {
        for (micros, expected) in [
            (5_000, "Cost Recorded $0.005 USD (partial, status unknown)"),
            (15_000, "Cost Recorded $0.015 USD (partial, status unknown)"),
        ] {
            let usage = mission_usage(
                UsageStatus::Unknown,
                UsageCoverage::Partial,
                UsageCoverage::Unknown,
                vec![cost(micros, "USD")],
                None,
            );

            assert_eq!(mission_usage_summary(&usage).cost_line, expected);
        }
    }

    #[test]
    fn mission_partial_provider_reported_usage_uses_neutral_recorded_wording() {
        let usage = mission_usage(
            UsageStatus::ProviderReported,
            UsageCoverage::Partial,
            UsageCoverage::Partial,
            vec![cost(25_000, "USD")],
            Some(hull_core::TokenUsage {
                input: 4,
                output: 6,
                ..Default::default()
            }),
        );

        assert_eq!(
            mission_usage_summary(&usage),
            MissionUsageSummary {
                cost_line: "Cost Recorded $0.025 USD (partial)".to_owned(),
                token_line: "Tokens Recorded 10 (partial)".to_owned(),
            }
        );
    }

    #[test]
    fn mission_usage_summary_marks_partial_estimates_and_separates_currencies() {
        let usage = mission_usage(
            UsageStatus::Estimated,
            UsageCoverage::Partial,
            UsageCoverage::Partial,
            vec![cost(1_230_000, "USD"), cost(500_000, "EUR")],
            Some(hull_core::TokenUsage {
                input: 2,
                output: 3,
                ..Default::default()
            }),
        );

        let summary = mission_usage_summary(&usage);
        assert_eq!(
            summary,
            MissionUsageSummary {
                cost_line: "Cost Recorded est. $1.23 USD · €0.50 EUR (partial)".to_owned(),
                token_line: "Tokens Recorded est. 5 (partial)".to_owned(),
            }
        );
        assert_eq!(
            summary.compact_line(),
            "Cost Recorded est. $1.23 USD · €0.50 EUR (partial) · Tokens Recorded est. 5 (partial)"
        );
    }

    #[test]
    fn mission_usage_refresh_coalesces_overlapping_requests() {
        let mut refresh = MissionUsageRefresh::default();
        assert!(refresh.request());
        assert!(!refresh.request());
        assert!(!refresh.request());
        assert!(refresh.finish());
        assert!(refresh.request());
        assert!(!refresh.finish());
    }

    #[test]
    fn mission_usage_ignores_stale_selection_and_generation_results() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Project");
        let mission = hull_core::MissionId::new();
        let stale_generation = home.begin_mission_usage_load(mission);
        let current_generation = home.begin_mission_usage_load(mission);
        let usage = mission_usage(
            UsageStatus::ProviderReported,
            UsageCoverage::Complete,
            UsageCoverage::Complete,
            vec![cost(250_000, "USD")],
            Some(hull_core::TokenUsage::default()),
        );

        assert!(!home.apply_mission_usage(
            &selection,
            mission,
            stale_generation,
            Ok(usage.clone()),
        ));
        assert!(matches!(home.mission_usage, ProjectHomeSection::Loading));
        assert!(home.apply_mission_usage(
            &selection,
            mission,
            current_generation,
            Ok(usage.clone())
        ));
        let other_mission = hull_core::MissionId::new();
        assert!(!home.apply_mission_usage(
            &selection,
            other_mission,
            current_generation,
            Ok(usage.clone())
        ));

        let other_selection = ProjectSelection::new(project, hull_core::CommandId::new());
        assert!(!home.apply_mission_usage(
            &other_selection,
            mission,
            current_generation,
            Ok(usage),
        ));
    }

    #[test]
    fn project_cost_sums_by_currency_and_preserves_partial_coverage() {
        let snapshot = snapshot(
            ProjectId::new(),
            hull_core::EventCursor::ZERO,
            vec![
                usage(UsageCoverage::Partial, vec![cost(1_200_000, "USD")]),
                usage(
                    UsageCoverage::Complete,
                    vec![cost(300_000, "USD"), cost(900_000, "EUR")],
                ),
            ],
        );
        let summary = ProjectCostSummary::from_snapshot(&snapshot);
        assert_eq!(summary.coverage, ProjectCostCoverage::Partial);
        assert_eq!(
            summary.amounts,
            vec![cost(900_000, "EUR"), cost(1_500_000, "USD")]
        );
    }

    #[test]
    fn unknown_usage_never_becomes_a_zero_cost() {
        let snapshot = snapshot(
            ProjectId::new(),
            hull_core::EventCursor::ZERO,
            vec![usage(UsageCoverage::Unknown, Vec::new())],
        );
        let summary = ProjectCostSummary::from_snapshot(&snapshot);
        assert_eq!(summary.coverage, ProjectCostCoverage::Unknown);
        assert_eq!(summary.amounts, Vec::<CostAmount>::new());
    }

    #[test]
    fn known_costs_remain_a_lower_bound_when_another_seat_is_unknown() {
        let snapshot = snapshot(
            ProjectId::new(),
            hull_core::EventCursor::ZERO,
            vec![
                usage(UsageCoverage::Complete, vec![cost(1_250_000, "USD")]),
                ViewAvailability::Unknown,
            ],
        );
        let summary = ProjectCostSummary::from_snapshot(&snapshot);
        assert_eq!(summary.coverage, ProjectCostCoverage::Partial);
        assert_eq!(summary.amounts, vec![cost(1_250_000, "USD")]);
    }

    #[test]
    fn cost_sum_overflow_is_reported_as_unknown() {
        let snapshot = snapshot(
            ProjectId::new(),
            hull_core::EventCursor::ZERO,
            vec![
                usage(UsageCoverage::Complete, vec![cost(u64::MAX, "USD")]),
                usage(UsageCoverage::Complete, vec![cost(1, "USD")]),
            ],
        );
        assert_eq!(
            ProjectCostSummary::from_snapshot(&snapshot).coverage,
            ProjectCostCoverage::Unknown
        );
    }

    #[test]
    fn delayed_home_load_keeps_newer_event_seats_but_applies_other_sections() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Project");
        let snapshot_a = snapshot(
            project,
            hull_core::EventCursor::new(10),
            vec![usage(UsageCoverage::Complete, vec![cost(100, "USD")])],
        );
        let snapshot_b = snapshot(
            project,
            hull_core::EventCursor::new(11),
            vec![
                usage(UsageCoverage::Complete, vec![cost(200, "USD")]),
                usage(UsageCoverage::Complete, vec![cost(300, "USD")]),
            ],
        );
        let snapshot_b_cursor = snapshot_b.cursor;
        assert!(!projection_cursor_is_current(
            snapshot_a.cursor,
            Some(snapshot_b_cursor),
        ));
        assert!(home.apply_sections(
            home_outcome(selection, snapshot_b, Err(ProjectLoadError::Busy)),
            true,
        ));
        let newer_cost = home.cost.clone();

        // Event projection B has been applied, but the page ack may still be at A while the
        // delayed home load carrying snapshot A completes.
        let may_apply_a =
            home_seat_snapshot_is_current(Some(snapshot_a.cursor), Some(snapshot_b_cursor));
        assert!(!may_apply_a);
        assert!(home.apply_sections(
            home_outcome(selection, snapshot_a, Ok(Vec::new())),
            may_apply_a,
        ));

        let ProjectHomeSection::Ready(seats) = &home.seats else {
            panic!("the newer event-projected seats remain available");
        };
        assert_eq!(seats.len(), 2);
        assert_eq!(home.cost, newer_cost);
        assert!(matches!(
            home.todo_plans,
            ProjectHomeSection::Failed(ProjectLoadError::Busy)
        ));
    }

    #[test]
    fn older_recently_done_snapshot_cannot_replace_newer_acceptance_page() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Project");

        assert!(home.apply_recently_done(Ok(recently_done_snapshot(
            project,
            hull_core::EventCursor::new(12),
        ))));
        assert!(!home.apply_recently_done(Ok(recently_done_snapshot(
            project,
            hull_core::EventCursor::new(11),
        ))));

        let ProjectHomeSection::Ready(snapshot) = &home.recently_done else {
            panic!("the newest accepted-work page remains available");
        };
        assert_eq!(snapshot.work_cursor, hull_core::EventCursor::new(12));
    }

    #[test]
    fn older_mission_tree_cannot_replace_a_newer_project_snapshot() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let newer_view = snapshot(project, hull_core::EventCursor::new(11), Vec::new());
        let older_view = snapshot(project, hull_core::EventCursor::new(10), Vec::new());
        let mut newer = home_outcome(selection, newer_view, Ok(Vec::new()));
        newer.mission_tree = Ok(hull_runtime::ProjectMissionSnapshot {
            project,
            cursor: hull_core::EventCursor::new(11),
            missions: Vec::new(),
        });
        let mut older = home_outcome(selection, older_view, Ok(Vec::new()));
        older.mission_tree = Ok(hull_runtime::ProjectMissionSnapshot {
            project,
            cursor: hull_core::EventCursor::new(10),
            missions: Vec::new(),
        });

        let mut home = ProjectHomeModel::new(selection, "Project");
        assert!(home.apply_event_sections(&newer, true));
        assert!(home.apply_event_sections(&older, true));
        assert!(matches!(
            &home.mission_tree,
            ProjectHomeSection::Ready(snapshot) if snapshot.cursor == hull_core::EventCursor::new(11)
        ));
    }

    #[test]
    fn older_event_projection_cannot_regress_home_metadata_or_saved_plans() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let seat = SeatId::new();
        let plan = hull_core::TodoPlan {
            project,
            seat,
            revision: 2,
            items: Vec::new(),
        };
        let newer_snapshot = snapshot(project, hull_core::EventCursor::new(11), Vec::new());
        let mut newer = home_outcome(
            selection,
            newer_snapshot,
            Ok(vec![ProjectHomeTodo {
                seat,
                seat_name: "Builder".into(),
                plan: Ok(plan),
            }]),
        );
        newer.roster = Ok(project_roster(project, "Renamed project", 12));
        newer.needs_you = Ok(hull_runtime::DecisionInboxPage {
            decisions: Vec::new(),
            high_water: hull_core::EventCursor::new(13),
            next: None,
        });

        let mut older = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::new(10), Vec::new()),
            Ok(Vec::new()),
        );
        older.roster = Ok(project_roster(project, "Original project", 10));
        older.needs_you = Ok(hull_runtime::DecisionInboxPage {
            decisions: Vec::new(),
            high_water: hull_core::EventCursor::new(10),
            next: None,
        });

        let mut home = ProjectHomeModel::new(selection, "Fallback");
        assert!(home.apply_event_sections(&newer, true));
        assert!(home.apply_event_sections(&older, true));

        assert_eq!(home.project_name(), "Renamed project");
        assert!(matches!(home.needs_you, ProjectHomeSection::Ready(_)));
        assert!(matches!(
            &home.todo_plans,
            ProjectHomeSection::Ready(plans)
                if plans.len() == 1 && plans[0].plan.as_ref().is_ok_and(|plan| plan.revision == 2)
        ));
    }

    #[test]
    fn older_work_projection_cannot_regress_active_work_independent_of_seat_cursor() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut newer = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::new(30), Vec::new()),
            Ok(Vec::new()),
        );
        newer.active_work = Ok(empty_active_work(project, hull_core::EventCursor::new(12)));
        let mut older = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::new(31), Vec::new()),
            Ok(Vec::new()),
        );
        older.active_work = Ok(empty_active_work(project, hull_core::EventCursor::new(11)));

        let mut home = ProjectHomeModel::new(selection, "Project");
        assert!(home.apply_event_sections(&newer, true));
        assert!(home.apply_event_sections(&older, true));

        assert_eq!(
            home.active_work_cursor,
            Some(hull_core::EventCursor::new(12))
        );
        assert!(matches!(
            &home.active_work,
            ProjectHomeSection::Ready(snapshot) if snapshot.work_cursor == hull_core::EventCursor::new(12)
        ));
    }

    #[test]
    fn older_active_work_load_cannot_clear_a_current_recovery_issue() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut current = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::new(30), Vec::new()),
            Ok(Vec::new()),
        );
        current.active_work = Ok(empty_active_work(project, hull_core::EventCursor::new(12)));
        current.recovery_issue = Some(ProjectRecoveryIssue::MissingRoot);

        let mut stale = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::new(31), Vec::new()),
            Ok(Vec::new()),
        );
        stale.active_work = Ok(empty_active_work(project, hull_core::EventCursor::new(11)));

        let mut home = ProjectHomeModel::new(selection, "Project");
        assert!(home.apply_event_sections(&current, true));
        assert!(home.apply_event_sections(&stale, true));
        assert_eq!(home.recovery_issue, Some(ProjectRecoveryIssue::MissingRoot));
    }

    #[test]
    fn newer_work_keeps_running_facts_from_newer_or_unavailable_seat_reads() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let task = hull_core::TaskId::new();
        let known_running_seat = SeatId::new();
        let mut newest_work = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::new(30), Vec::new()),
            Ok(Vec::new()),
        );
        newest_work.active_work = Ok(active_work_with_seats(
            project,
            hull_core::EventCursor::new(10),
            ViewAvailability::Available(hull_runtime::ActiveWorkSeatFreshness {
                cursor: hull_core::EventCursor::new(40),
                observed_at: hull_core::Timestamp::now(),
            }),
            task,
            "Current work",
            vec![known_running_seat],
        ));

        let mut stale_seats = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::new(31), Vec::new()),
            Ok(Vec::new()),
        );
        stale_seats.active_work = Ok(active_work_with_seats(
            project,
            hull_core::EventCursor::new(11),
            ViewAvailability::Available(hull_runtime::ActiveWorkSeatFreshness {
                cursor: hull_core::EventCursor::new(39),
                observed_at: hull_core::Timestamp::now(),
            }),
            task,
            "Renamed work",
            Vec::new(),
        ));

        let mut unavailable_seats = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::new(32), Vec::new()),
            Ok(Vec::new()),
        );
        unavailable_seats.active_work = Ok(active_work_with_seats(
            project,
            hull_core::EventCursor::new(12),
            ViewAvailability::Unavailable,
            task,
            "Newest work title",
            Vec::new(),
        ));

        let mut unknown_seats = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::new(33), Vec::new()),
            Ok(Vec::new()),
        );
        unknown_seats.active_work = Ok(active_work_with_seats(
            project,
            hull_core::EventCursor::new(13),
            ViewAvailability::Unknown,
            task,
            "Newest work title",
            Vec::new(),
        ));

        let mut home = ProjectHomeModel::new(selection, "Project");
        assert!(home.apply_event_sections(&newest_work, true));
        assert!(home.apply_event_sections(&stale_seats, true));
        assert!(home.apply_event_sections(&unavailable_seats, true));
        assert!(home.apply_event_sections(&unknown_seats, true));

        let ProjectHomeSection::Ready(active_work) = &home.active_work else {
            panic!("active work remains available");
        };
        assert_eq!(
            home.active_work_cursor,
            Some(hull_core::EventCursor::new(13))
        );
        assert_eq!(active_work.items[0].title, "Newest work title");
        assert_eq!(
            active_work.items[0].observed_active_seat_ids,
            ViewAvailability::Available(vec![known_running_seat])
        );
        assert!(matches!(
            &active_work.seat_snapshot,
            ViewAvailability::Available(freshness)
                if freshness.cursor == hull_core::EventCursor::new(40)
        ));
        assert_eq!(
            home.active_work_seat_freshness
                .map(|freshness| freshness.cursor),
            Some(hull_core::EventCursor::new(40))
        );
    }

    #[test]
    fn newer_active_work_seat_read_updates_running_facts_without_regressing_work() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let task = hull_core::TaskId::new();
        let running_seat = SeatId::new();
        let mut newer_work = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::new(30), Vec::new()),
            Ok(Vec::new()),
        );
        newer_work.active_work = Ok(active_work_with_seats(
            project,
            hull_core::EventCursor::new(12),
            ViewAvailability::Available(hull_runtime::ActiveWorkSeatFreshness {
                cursor: hull_core::EventCursor::new(40),
                observed_at: hull_core::Timestamp::now(),
            }),
            task,
            "Current work title",
            Vec::new(),
        ));
        let mut older_work = home_outcome(
            selection,
            snapshot(project, hull_core::EventCursor::new(31), Vec::new()),
            Ok(Vec::new()),
        );
        older_work.active_work = Ok(active_work_with_seats(
            project,
            hull_core::EventCursor::new(11),
            ViewAvailability::Available(hull_runtime::ActiveWorkSeatFreshness {
                cursor: hull_core::EventCursor::new(41),
                observed_at: hull_core::Timestamp::now(),
            }),
            task,
            "Stale work title",
            vec![running_seat],
        ));

        let mut home = ProjectHomeModel::new(selection, "Project");
        assert!(home.apply_event_sections(&newer_work, true));
        assert!(home.apply_event_sections(&older_work, true));

        let ProjectHomeSection::Ready(active_work) = &home.active_work else {
            panic!("active work remains available");
        };
        assert_eq!(
            home.active_work_cursor,
            Some(hull_core::EventCursor::new(12))
        );
        assert_eq!(active_work.items[0].title, "Current work title");
        assert_eq!(
            active_work.items[0].observed_active_seat_ids,
            ViewAvailability::Available(vec![running_seat])
        );
        assert!(matches!(
            &active_work.seat_snapshot,
            ViewAvailability::Available(freshness)
                if freshness.cursor == hull_core::EventCursor::new(41)
        ));
    }

    #[test]
    fn newer_seat_projection_preserves_roster_context_when_roster_cursor_is_stale() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let seat = SeatId::new();
        let pod = PodId::new();

        let mut home = ProjectHomeModel::new(selection, "Fallback");
        let mut previous_seat_view = snapshot(
            project,
            hull_core::EventCursor::new(20),
            vec![usage(UsageCoverage::Unknown, Vec::new())],
        );
        previous_seat_view.seats[0].seat = seat;
        home.metadata = ProjectHomeSection::Ready(ProjectRecord {
            id: project,
            name: "Project".into(),
            root: None,
            created_at: None,
        });
        home.metadata_cursor = Some(hull_core::EventCursor::new(25));
        home.seats = ProjectHomeSection::Ready(vec![ProjectHomeSeat {
            view: previous_seat_view.seats.remove(0),
            role: Some("Builder".into()),
            pod: Some(pod),
        }]);

        let mut mixed = home_outcome(
            selection,
            snapshot(
                project,
                hull_core::EventCursor::new(22),
                vec![usage(UsageCoverage::Unknown, Vec::new())],
            ),
            Ok(Vec::new()),
        );
        if let Ok(view) = &mut mixed.seat_view {
            view.seats[0].seat = seat;
        }

        assert!(home.apply_event_sections(&mixed, true));
        assert_eq!(home.project_name(), "Project");
        let ProjectHomeSection::Ready(seats) = &home.seats else {
            panic!("the newer seat projection remains available");
        };
        assert_eq!(seats.len(), 1);
        assert_eq!(seats[0].role.as_deref(), Some("Builder"));
        assert_eq!(seats[0].pod, Some(pod));
    }

    #[test]
    fn visible_project_identity_requires_matching_ready_metadata_and_named_seat() {
        let project = ProjectId::new();
        let selection = ProjectSelection::new(project, hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Fallback");
        assert!(!home.has_visible_project_identity());

        home.metadata = ProjectHomeSection::Ready(ProjectRecord {
            id: project,
            name: "Launch Fixture".to_owned(),
            root: None,
            created_at: None,
        });
        let mut seat = snapshot(
            project,
            hull_core::EventCursor::ZERO,
            vec![usage(UsageCoverage::Unknown, Vec::new())],
        )
        .seats
        .remove(0);
        seat.display_name = "Launch Seat".to_owned();
        home.seats = ProjectHomeSection::Ready(vec![ProjectHomeSeat {
            view: seat,
            role: Some("builder".to_owned()),
            pod: None,
        }]);
        assert!(home.has_visible_project_identity());

        if let ProjectHomeSection::Ready(seats) = &mut home.seats {
            seats[0].view.display_name.clear();
        }
        assert!(!home.has_visible_project_identity());
    }

    fn project_roster(project: ProjectId, name: &str, cursor: u64) -> hull_runtime::ProjectRoster {
        hull_runtime::ProjectRoster {
            project: ProjectRecord {
                id: project,
                name: name.into(),
                root: None,
                created_at: None,
            },
            pods: Vec::new(),
            seats: Vec::new(),
            cursor: hull_core::EventCursor::new(cursor),
            has_more: false,
        }
    }

    fn home_outcome(
        selection: ProjectSelection,
        seat_view: SeatViewSnapshot,
        todo_plans: Result<Vec<ProjectHomeTodo>, ProjectLoadError>,
    ) -> ProjectHomeLoadOutcome {
        ProjectHomeLoadOutcome {
            selection,
            roster: Err(ProjectLoadError::Busy),
            seat_view: Ok(seat_view),
            mission_tree: Err(ProjectLoadError::Busy),
            active_work: Ok(empty_active_work(
                selection.project(),
                hull_core::EventCursor::ZERO,
            )),
            lead_designation: Err(ProjectLoadError::Busy),
            needs_you: Err(ProjectLoadError::Busy),
            todo_plans,
            recently_done: Err(ProjectLoadError::Busy),
            folder_issue: None,
            folder_health_confirmed: false,
            legacy_rootless_fallback_path: None,
            legacy_rootless_fallback_verified: false,
            recovery_issue: None,
            observed_at: hull_core::Timestamp::now(),
        }
    }

    fn empty_active_work(
        project: ProjectId,
        work_cursor: hull_core::EventCursor,
    ) -> ProjectActiveWorkSnapshot {
        ProjectActiveWorkSnapshot {
            project,
            items: Vec::new(),
            has_more: false,
            work_cursor,
            seat_snapshot: ViewAvailability::Unknown,
        }
    }

    fn recently_done_snapshot(
        project: ProjectId,
        work_cursor: hull_core::EventCursor,
    ) -> ProjectRecentlyDoneSnapshot {
        ProjectRecentlyDoneSnapshot {
            project,
            items: Vec::new(),
            has_more: false,
            work_cursor,
        }
    }

    fn active_work_with_seats(
        project: ProjectId,
        work_cursor: hull_core::EventCursor,
        seat_snapshot: ViewAvailability<hull_runtime::ActiveWorkSeatFreshness>,
        task: hull_core::TaskId,
        title: &str,
        running_seats: Vec<SeatId>,
    ) -> ProjectActiveWorkSnapshot {
        ProjectActiveWorkSnapshot {
            project,
            items: vec![hull_runtime::ProjectActiveWorkItem {
                task,
                title: title.to_owned(),
                scope: ViewAvailability::Unknown,
                cancellation: None,
                observed_active_seat_ids: match &seat_snapshot {
                    ViewAvailability::Available(_) => ViewAvailability::Available(running_seats),
                    ViewAvailability::Unknown => ViewAvailability::Unknown,
                    ViewAvailability::Unavailable => ViewAvailability::Unavailable,
                    ViewAvailability::Unsupported => ViewAvailability::Unsupported,
                },
                observed_active_seat_ids_coverage: match &seat_snapshot {
                    ViewAvailability::Available(_) => ViewAvailability::Available(()),
                    ViewAvailability::Unknown => ViewAvailability::Unknown,
                    ViewAvailability::Unavailable => ViewAvailability::Unavailable,
                    ViewAvailability::Unsupported => ViewAvailability::Unsupported,
                },
                recorded_running_seat_ids: match &seat_snapshot {
                    ViewAvailability::Available(_) => ViewAvailability::Available(Vec::new()),
                    ViewAvailability::Unknown => ViewAvailability::Unknown,
                    ViewAvailability::Unavailable => ViewAvailability::Unavailable,
                    ViewAvailability::Unsupported => ViewAvailability::Unsupported,
                },
                recorded_running_seat_ids_coverage: match &seat_snapshot {
                    ViewAvailability::Available(_) => ViewAvailability::Available(()),
                    ViewAvailability::Unknown => ViewAvailability::Unknown,
                    ViewAvailability::Unavailable => ViewAvailability::Unavailable,
                    ViewAvailability::Unsupported => ViewAvailability::Unsupported,
                },
                pending_obligations: ViewAvailability::Available(
                    hull_runtime::PendingWorkObligations {
                        count: 1,
                        owner_seat_ids: Vec::new(),
                    },
                ),
            }],
            has_more: false,
            work_cursor,
            seat_snapshot,
        }
    }
}
