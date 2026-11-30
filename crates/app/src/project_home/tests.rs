use super::*;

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
fn seat_header_resolves_pod_from_the_matching_project_roster() {
    use hull_core::{ExecutionState, LastActivity, SeatAttention, UsageSubject, UsageTotals};

    let project = ProjectId::new();
    let seat_id = SeatId::new();
    let pod_id = PodId::new();
    let mut home = ProjectHomeModel::new(
        ProjectSelection::new(project, hull_core::CommandId::new()),
        "Project",
    );
    home.pods = ProjectHomeSection::Ready(vec![PodRecord {
        id: pod_id,
        project,
        name: "Delivery".to_owned(),
        created_at: hull_core::Timestamp::now(),
    }]);
    let mut seat = SeatView {
        project,
        seat: seat_id,
        pod: Err(ViewError::Unsupported),
        display_name: "Builder".to_owned(),
        icon: None,
        execution: ExecutionState::Idle,
        attention: SeatAttention::None,
        current_task: Ok(None),
        current_run: Ok(None),
        route_label: Err(ViewError::Unknown),
        last_activity: LastActivity::Unknown,
        usage: UsageTotals::empty(UsageSubject::Seat(seat_id)),
    };
    let mut home_seat = ProjectHomeSeat {
        view: seat.clone(),
        role: Some("worker".to_owned()),
        pod: Some(pod_id),
    };
    home.seats = ProjectHomeSection::Ready(vec![home_seat.clone()]);
    assert_eq!(
        home.header_details_for_seat(&seat).1.as_deref(),
        Some("Delivery")
    );

    home_seat.pod = Some(PodId::new());
    home.seats = ProjectHomeSection::Ready(vec![home_seat.clone()]);
    assert_eq!(home.header_details_for_seat(&seat).1, None);
    home.seats = ProjectHomeSection::Loading;
    assert_eq!(home.header_details_for_seat(&seat).1, None);
    home_seat.pod = Some(pod_id);
    home.seats = ProjectHomeSection::Ready(vec![home_seat]);
    home.pods = ProjectHomeSection::Loading;
    assert_eq!(home.header_details_for_seat(&seat).1, None);
    home.pods = ProjectHomeSection::Ready(vec![PodRecord {
        id: pod_id,
        project: ProjectId::new(),
        name: "Wrong project".to_owned(),
        created_at: hull_core::Timestamp::now(),
    }]);
    assert_eq!(home.header_details_for_seat(&seat).1, None);
    seat.project = ProjectId::new();
    assert_eq!(home.header_details_for_seat(&seat).1, None);
}

#[test]
fn stale_mission_usage_from_a_previous_selection_does_not_replace_loading_state() {
    let project = ProjectId::new();
    let mission = hull_core::MissionId::new();
    let scope =
        hull_core::Scope::new(project, Some(mission), None).expect("mission scope is valid");
    let old_selection =
        ProjectSelection::new_with_scope(project, Some(scope), hull_core::CommandId::new());
    let current_selection =
        ProjectSelection::new_with_scope(project, Some(scope), hull_core::CommandId::new());
    let mut home = ProjectHomeModel::new(current_selection, "Project");
    home.begin_mission_usage_load(mission);

    assert!(!home.apply_mission_usage(
        &old_selection,
        mission,
        Ok(UsageTotals::empty(hull_core::UsageSubject::Mission(
            mission
        ))),
    ));
    assert!(matches!(home.mission_usage, ProjectHomeSection::Loading));
}

#[test]
fn project_cost_sums_seats_and_stays_partial_when_a_response_had_no_price() {
    let snapshot = snapshot(
        ProjectId::new(),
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
    let mut newest_work = home_outcome(selection, snapshot(project, Vec::new()));
    newest_work.active_work = Ok(active_work_with_seats(
        project,
        Ok(hull_runtime::ActiveWorkSeatFreshness {
            observed_at: hull_core::Timestamp::now(),
        }),
        task,
        "Current work",
        vec![known_running_seat],
    ));

    let mut home = ProjectHomeModel::new(selection, "Project");
    assert!(home.apply_event_sections(&newest_work));
    for (freshness, title) in [
        (
            Ok(hull_runtime::ActiveWorkSeatFreshness {
                observed_at: hull_core::Timestamp::from_utc(
                    hull_core::Timestamp::now().as_utc() - jiff::SignedDuration::from_secs(60),
                )
                .unwrap(),
            }),
            "Renamed work",
        ),
        (Err(ViewError::Unavailable), "Earlier work title"),
        (Err(ViewError::Unknown), "Newest work title"),
    ] {
        let mut outcome = home_outcome(selection, snapshot(project, Vec::new()));
        outcome.active_work = Ok(active_work_with_seats(
            project,
            freshness,
            task,
            title,
            Vec::new(),
        ));
        assert!(home.apply_event_sections(&outcome));
    }

    let ProjectHomeSection::Ready(active_work) = &home.active_work else {
        panic!("active work remains available");
    };
    assert_eq!(active_work.items[0].title, "Newest work title");
    assert_eq!(
        active_work.items[0].observed_active_seat_ids,
        Ok(vec![known_running_seat])
    );
}

fn snapshot(project: ProjectId, usages: Vec<hull_core::UsageTotals>) -> SeatViewSnapshot {
    use hull_core::{ExecutionState, LastActivity, SeatAttention, ViewError};
    SeatViewSnapshot {
        project,
        observed_at: hull_core::Timestamp::now(),
        availability: Ok(()),
        seats: usages
            .into_iter()
            .enumerate()
            .map(|(index, usage)| SeatView {
                project,
                seat: SeatId::new(),
                pod: Err(ViewError::Unknown),
                display_name: format!("Seat {index}"),
                icon: None,
                execution: ExecutionState::Idle,
                attention: SeatAttention::None,
                current_task: Ok(None),
                current_run: Ok(None),
                route_label: Err(ViewError::Unknown),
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
        active_work: Ok(empty_active_work(selection.project())),
        completed_work: Ok(hull_runtime::ProjectCompletedWorkPage {
            items: Vec::new(),
            next_offset: None,
        }),
        lead_designation: Err(ProjectLoadError::Busy),
        needs_you: Err(ProjectLoadError::Busy),
        archived: None,
        folder_issue: None,
        folder_health_confirmed: false,
        recovery_issue: None,
        team_file_rejected: None,
        host_mcp_failures: None,
    }
}

fn empty_active_work(project: ProjectId) -> ProjectActiveWorkSnapshot {
    ProjectActiveWorkSnapshot {
        project,
        items: Vec::new(),
        has_more: false,
        seat_snapshot: Err(ViewError::Unknown),
    }
}

fn active_work_with_seats(
    project: ProjectId,
    seat_snapshot: Result<hull_runtime::ActiveWorkSeatFreshness, ViewError>,
    task: hull_core::TaskId,
    title: &str,
    running_seats: Vec<SeatId>,
) -> ProjectActiveWorkSnapshot {
    ProjectActiveWorkSnapshot {
        project,
        items: vec![hull_runtime::ProjectActiveWorkItem {
            task,
            title: title.to_owned(),
            scope: None,
            cancellation: None,
            observed_active_seat_ids: match &seat_snapshot {
                Ok(_) => Ok(running_seats),
                Err(ViewError::Unknown) => Err(ViewError::Unknown),
                Err(ViewError::Unavailable) => Err(ViewError::Unavailable),
                Err(ViewError::Unsupported) => Err(ViewError::Unsupported),
            },
            observed_active_seat_ids_coverage: match &seat_snapshot {
                Ok(_) => Ok(()),
                Err(ViewError::Unknown) => Err(ViewError::Unknown),
                Err(ViewError::Unavailable) => Err(ViewError::Unavailable),
                Err(ViewError::Unsupported) => Err(ViewError::Unsupported),
            },
            recorded_running_seat_ids: match &seat_snapshot {
                Ok(_) => Ok(Vec::new()),
                Err(ViewError::Unknown) => Err(ViewError::Unknown),
                Err(ViewError::Unavailable) => Err(ViewError::Unavailable),
                Err(ViewError::Unsupported) => Err(ViewError::Unsupported),
            },
            recorded_running_seat_ids_coverage: match &seat_snapshot {
                Ok(_) => Ok(()),
                Err(ViewError::Unknown) => Err(ViewError::Unknown),
                Err(ViewError::Unavailable) => Err(ViewError::Unavailable),
                Err(ViewError::Unsupported) => Err(ViewError::Unsupported),
            },
            pending_obligations: Ok(hull_core::PendingWorkObligations {
                count: 1,
                owner_seat_ids: Vec::new(),
            }),
        }],
        has_more: false,
        seat_snapshot,
    }
}

#[test]
fn queued_work_is_waiting_not_idle_and_unknown_pages_do_not_claim_idle() {
    let project = ProjectId::new();
    let selection = ProjectSelection::new(project, hull_core::CommandId::new());
    let seat = snapshot(project, vec![usage(0, 0, 0)]).seats.remove(0);
    let mut seat = ProjectHomeSeat {
        view: seat,
        role: None,
        pod: None,
    };
    let mut work = active_work_with_seats(
        project,
        Ok(hull_runtime::ActiveWorkSeatFreshness {
            observed_at: hull_core::Timestamp::now(),
        }),
        hull_core::TaskId::new(),
        "Queued",
        Vec::new(),
    );
    work.items[0].pending_obligations = Ok(hull_core::PendingWorkObligations {
        count: 1,
        owner_seat_ids: vec![seat.view.seat],
    });
    let mut home = ProjectHomeModel::new(selection, "Project");
    home.active_work = ProjectHomeSection::Ready(work);
    assert_eq!(home.seat_status(&seat), ProjectSeatStatus::Queued);
    seat.view.current_task = Ok(Some(hull_core::SeatTaskSummary {
        id: hull_core::TaskId::new(),
        title: "Queued".into(),
    }));
    assert_eq!(home.seat_status(&seat), ProjectSeatStatus::Queued);
    seat.view.current_task = Ok(None);
    if let ProjectHomeSection::Ready(work) = &mut home.active_work {
        work.items.clear();
        work.has_more = true;
    }
    assert_eq!(home.seat_status(&seat), ProjectSeatStatus::Unknown);
    if let ProjectHomeSection::Ready(work) = &mut home.active_work {
        work.has_more = false;
    }
    assert_eq!(home.seat_status(&seat), ProjectSeatStatus::Idle);
}

#[test]
fn project_lead_header_role_follows_the_designation_not_the_role_string() {
    let project = ProjectId::new();
    let selection = ProjectSelection::new(project, hull_core::CommandId::new());
    let (former_lead, new_lead) = (SeatId::new(), SeatId::new());
    let seats = [(former_lead, "operator"), (new_lead, "reviewer")]
        .into_iter()
        .map(|(seat, role)| {
            let mut view = snapshot(project, vec![usage(0, 0, 0)]).seats.remove(0);
            view.seat = seat;
            ProjectHomeSeat {
                view,
                role: Some(role.to_owned()),
                pod: None,
            }
        })
        .collect();
    let mut home = ProjectHomeModel::new(selection, "Project");
    home.seats = ProjectHomeSection::Ready(seats);

    let designate = |home: &mut ProjectHomeModel, seat| {
        home.lead_designation = ProjectHomeSection::Ready(ProjectLeadDesignation {
            state: hull_core::ProjectLeadState::Designated,
            seat: Some(seat),
        });
    };
    designate(&mut home, former_lead);
    assert_eq!(
        home.header_role_for_seat(project, former_lead).as_deref(),
        Some("Project lead")
    );
    assert_eq!(
        home.header_role_for_seat(project, new_lead).as_deref(),
        Some("reviewer")
    );

    designate(&mut home, new_lead);
    assert_eq!(
        home.header_role_for_seat(project, new_lead).as_deref(),
        Some("Project lead")
    );
    assert_eq!(
        home.header_role_for_seat(project, former_lead).as_deref(),
        Some("operator"),
        "a seat that only has the old role string is no longer called the project lead"
    );
}
