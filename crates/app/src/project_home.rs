//! Data model for the project home screen. Rendering and shell navigation remain shell-owned.

use crate::shell::runtime_data::{
    ProjectHomeLoadOutcome, ProjectHomeTodo, ProjectLoadError, ProjectSelection,
};
use hull_core::{
    CostAmount, DecisionSnapshot, ProjectId, SeatId, SeatView, SeatViewSnapshot, UsageCoverage,
    ViewAvailability,
};
use hull_runtime::ProjectRecord;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

#[derive(Debug)]
pub(crate) enum ProjectHomeSection<T> {
    Loading,
    Ready(T),
    Failed(ProjectLoadError),
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectHomeSeat {
    pub view: SeatView,
    pub role: Option<String>,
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
    pub seats: ProjectHomeSection<Vec<ProjectHomeSeat>>,
    pub todo_plans: ProjectHomeSection<Vec<ProjectHomeTodo>>,
    pub needs_you: ProjectHomeSection<NeedsYouSection>,
    pub cost: ProjectCostSummary,
    pub snoozed: HashSet<hull_core::DecisionId>,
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

impl ProjectHomeModel {
    pub(crate) fn new(selection: ProjectSelection, project_name: impl Into<String>) -> Self {
        Self {
            selection,
            project: selection.project(),
            fallback_name: project_name.into(),
            metadata: ProjectHomeSection::Loading,
            seats: ProjectHomeSection::Loading,
            todo_plans: ProjectHomeSection::Loading,
            needs_you: ProjectHomeSection::Loading,
            cost: ProjectCostSummary::unknown(),
            snoozed: HashSet::new(),
        }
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

        let ProjectHomeLoadOutcome {
            roster,
            seat_view,
            needs_you,
            todo_plans,
            observed_at,
            ..
        } = outcome;
        let mut seat_roles = HashMap::<SeatId, String>::new();
        let mut requester_names = HashMap::<SeatId, String>::new();
        if let Ok(roster) = &roster {
            for seat in &roster.seats {
                seat_roles.insert(seat.id, seat.role.clone());
                requester_names.insert(seat.id, seat.name.clone());
            }
        }
        self.metadata = match roster {
            Ok(roster) => ProjectHomeSection::Ready(roster.project),
            Err(error) => ProjectHomeSection::Failed(error),
        };

        if apply_seat_view {
            self.seats = match seat_view {
                Ok(snapshot) if snapshot.availability == ViewAvailability::Available(()) => {
                    self.cost = ProjectCostSummary::from_snapshot(&snapshot);
                    for seat in &snapshot.seats {
                        requester_names
                            .entry(seat.seat)
                            .or_insert_with(|| seat.display_name.clone());
                    }
                    ProjectHomeSection::Ready(
                        snapshot
                            .seats
                            .into_iter()
                            .map(|view| ProjectHomeSeat {
                                role: seat_roles.get(&view.seat).cloned(),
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

        self.todo_plans = match todo_plans {
            Ok(plans) => ProjectHomeSection::Ready(plans),
            Err(error) => ProjectHomeSection::Failed(error),
        };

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
        true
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
            ProjectHomeSection::Ready(project) => project.root.as_deref(),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{SeatUsage, UsageStatus};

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
        assert!(matches!(home.todo_plans, ProjectHomeSection::Ready(plans) if plans.is_empty()));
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
            needs_you: Err(ProjectLoadError::Busy),
            todo_plans,
            observed_at: hull_core::Timestamp::now(),
        }
    }
}
