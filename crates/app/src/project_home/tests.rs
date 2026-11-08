use super::*;
use hull_core::{SeatUsage, UsageStatus};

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
fn needs_you_rows_follow_mission_and_slice_scope_membership() {
    let (template, _) = crate::decisions::tests::fixture();
    let project = template.request.scope.project();
    let mission = hull_core::MissionId::new();
    let other_mission = hull_core::MissionId::new();
    let first_slice = hull_core::SliceId::new();
    let second_slice = hull_core::SliceId::new();
    let mut first = template.clone();
    first.request.scope = hull_core::Scope::new(project, Some(mission), Some(first_slice)).unwrap();
    let mut second = template.clone();
    second.request.id = hull_core::DecisionId::new();
    second.request.scope =
        hull_core::Scope::new(project, Some(mission), Some(second_slice)).unwrap();
    let mut unrelated = template.clone();
    unrelated.request.id = hull_core::DecisionId::new();
    unrelated.request.scope = hull_core::Scope::new(project, Some(other_mission), None).unwrap();
    let selection = ProjectSelection::new(project, hull_core::CommandId::new());
    let mut home = ProjectHomeModel::new(selection, "Project");
    home.needs_you = ProjectHomeSection::Ready(NeedsYouSection {
        rows: [first.clone(), second, unrelated]
            .into_iter()
            .map(|decision| NeedsYouRow {
                decision,
                requester_name: None,
                waiting_seconds: 0,
            })
            .collect(),
        next: None,
    });

    let mission_scope = hull_core::Scope::new(project, Some(mission), None).unwrap();
    let first_slice_scope =
        hull_core::Scope::new(project, Some(mission), Some(first_slice)).unwrap();
    let mission_rows = home
        .visible_needs_you_rows_in_scope(Some(mission_scope))
        .expect("Needs you is loaded");
    let slice_rows = home
        .visible_needs_you_rows_in_scope(Some(first_slice_scope))
        .expect("Needs you is loaded");

    assert_eq!(mission_rows.len(), 2);
    assert_eq!(slice_rows.len(), 1);
    assert_eq!(slice_rows[0].decision.request.id, first.request.id);
}

#[test]
fn needs_you_preview_expands_and_clears_hidden_selection_on_collapse() {
    let (template, _) = crate::decisions::tests::fixture();
    let project = template.request.scope.project();
    let rows = (0..7)
        .map(|index| {
            let mut decision = template.clone();
            decision.request.id = hull_core::DecisionId::new();
            NeedsYouRow {
                decision,
                requester_name: Some(format!("Seat {index}")),
                waiting_seconds: index,
            }
        })
        .collect();
    let selection = ProjectSelection::new(project, hull_core::CommandId::new());
    let mut home = ProjectHomeModel::new(selection, "Project");
    home.needs_you = ProjectHomeSection::Ready(NeedsYouSection { rows, next: None });

    assert_eq!(
        home.selectable_rows_in_scope(None).len(),
        NEEDS_YOU_PREVIEW_COUNT
    );
    home.toggle_needs_you_expanded();
    assert_eq!(home.selectable_rows_in_scope(None).len(), 7);
    let hidden = *home
        .selectable_rows_in_scope(None)
        .last()
        .expect("expanded row exists");
    home.selected_row = Some(hidden);

    home.toggle_needs_you_expanded();

    assert_eq!(
        home.selectable_rows_in_scope(None).len(),
        NEEDS_YOU_PREVIEW_COUNT
    );
    assert_eq!(home.selected_row, None);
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

    assert!(!home.apply_mission_usage(&selection, mission, stale_generation, Ok(usage.clone()),));
    assert!(matches!(home.mission_usage, ProjectHomeSection::Loading));
    assert!(home.apply_mission_usage(&selection, mission, current_generation, Ok(usage.clone())));
    let other_mission = hull_core::MissionId::new();
    assert!(!home.apply_mission_usage(
        &selection,
        other_mission,
        current_generation,
        Ok(usage.clone())
    ));

    let other_selection = ProjectSelection::new(project, hull_core::CommandId::new());
    assert!(!home.apply_mission_usage(&other_selection, mission, current_generation, Ok(usage),));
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
    assert!(home.apply_sections(home_outcome(selection, snapshot_b,), true,));
    let newer_cost = home.cost.clone();

    // Event projection B has been applied, but the page ack may still be at A while the
    // delayed home load carrying snapshot A completes.
    let may_apply_a =
        home_seat_snapshot_is_current(Some(snapshot_a.cursor), Some(snapshot_b_cursor));
    assert!(!may_apply_a);
    assert!(home.apply_sections(home_outcome(selection, snapshot_a,), may_apply_a,));

    let ProjectHomeSection::Ready(seats) = &home.seats else {
        panic!("the newer event-projected seats remain available");
    };
    assert_eq!(seats.len(), 2);
    assert_eq!(home.cost, newer_cost);
}

#[test]
fn older_work_projection_cannot_regress_active_work_independent_of_seat_cursor() {
    let project = ProjectId::new();
    let selection = ProjectSelection::new(project, hull_core::CommandId::new());
    let mut newer = home_outcome(
        selection,
        snapshot(project, hull_core::EventCursor::new(30), Vec::new()),
    );
    newer.active_work = Ok(empty_active_work(project, hull_core::EventCursor::new(12)));
    let mut older = home_outcome(
        selection,
        snapshot(project, hull_core::EventCursor::new(31), Vec::new()),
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
