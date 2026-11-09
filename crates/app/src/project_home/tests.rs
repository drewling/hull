use super::*;
use hull_core::{SeatUsage, UsageStatus};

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
fn newer_work_keeps_running_facts_from_newer_or_unavailable_seat_reads() {
    let project = ProjectId::new();
    let selection = ProjectSelection::new(project, hull_core::CommandId::new());
    let task = hull_core::TaskId::new();
    let known_running_seat = SeatId::new();
    let mut newest_work = home_outcome(
        selection,
        snapshot(project, hull_core::EventCursor::new(30), Vec::new()),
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

fn home_outcome(
    selection: ProjectSelection,
    seat_view: SeatViewSnapshot,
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
