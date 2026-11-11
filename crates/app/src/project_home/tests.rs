use super::*;

#[test]
fn snoozed_decisions_are_removed_from_the_shared_needs_you_projection() {
    let (first, _) = crate::decisions::test_support::fixture();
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
fn mission_usage_line_reads_unknown_price_as_tokens_only_never_zero() {
    let mission = hull_core::UsageSubject::Mission(hull_core::MissionId::new());
    assert_eq!(
        mission_usage_line(&hull_core::UsageTotals::empty(mission)),
        "No usage yet"
    );
    let mut unpriced = hull_core::UsageTotals::empty(mission);
    unpriced.input_tokens = 40;
    unpriced.cache_read_tokens = 60;
    unpriced.responses = 1;
    assert_eq!(
        mission_usage_line(&unpriced),
        "Tokens only · 60% cached · 100 tokens"
    );
}

#[test]
fn project_cost_sums_seats_and_stays_partial_when_a_response_had_no_price() {
    let snapshot = snapshot(
        ProjectId::new(),
        hull_core::EventCursor::ZERO,
        vec![usage(1_200_000, 2, 2), usage(300_000, 1, 0)],
    );
    let summary = ProjectCostSummary::from_snapshot(&snapshot).expect("snapshot is available");
    assert_eq!(
        (
            summary.cost_microusd,
            summary.responses,
            summary.priced_responses
        ),
        (1_500_000, 3, 2)
    );
    assert_eq!(
        crate::format::cost_label(
            summary.cost_microusd,
            summary.responses,
            summary.priced_responses
        ),
        Some("At least $1.50".to_owned())
    );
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
        "Earlier work title",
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
    assert_eq!(active_work.items[0].title, "Newest work title");
    assert_eq!(
        active_work.items[0].observed_active_seat_ids,
        ViewAvailability::Available(vec![known_running_seat])
    );
}

fn snapshot(
    project: ProjectId,
    cursor: hull_core::EventCursor,
    usages: Vec<hull_core::UsageTotals>,
) -> SeatViewSnapshot {
    use hull_core::{ExecutionState, LastActivity, SeatAttention, ViewAvailability};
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
                display_name: format!("Seat {index}"),
                execution: ExecutionState::Idle,
                attention: SeatAttention::None,
                current_task: ViewAvailability::Available(None),
                current_run: ViewAvailability::Available(None),
                route_label: ViewAvailability::Unknown,
                last_activity: LastActivity::Unknown,
                usage,
            })
            .collect(),
    }
}

fn usage(cost_microusd: u64, responses: u64, priced_responses: u64) -> hull_core::UsageTotals {
    hull_core::UsageTotals {
        cost_microusd,
        responses,
        priced_responses,
        ..hull_core::UsageTotals::empty(hull_core::UsageSubject::Seat(SeatId::new()))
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
        completed_work: Ok(Vec::new()),
        lead_designation: Err(ProjectLoadError::Busy),
        needs_you: Err(ProjectLoadError::Busy),
        folder_issue: None,
        folder_health_confirmed: false,
        recovery_issue: None,
        mcp_failures: None,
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
