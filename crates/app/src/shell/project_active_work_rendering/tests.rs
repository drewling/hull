use super::*;

#[test]
fn active_work_heading_shows_item_total() {
    assert_eq!(active_work_heading(3, false), "Active work · 3");
    assert_eq!(active_work_heading(3, true), "Active work · 3");
    assert_eq!(active_work_heading(0, false), "Active work · 0");
}

#[test]
fn active_work_meta_drops_segments_with_nothing_to_say() {
    assert_eq!(
        active_work_meta("Scope unavailable", "1 waiting to start", ""),
        "1 waiting to start"
    );
    assert_eq!(active_work_meta("Scope unknown", "Nothing waiting", ""), "");
}

use crate::runtime_data::ProjectRecoveryIssue;
use hull_core::{Actor, AttemptId, RunId, SeatId, TaskId, Timestamp, ViewError};

fn pending_item(
    running_seats: Result<Vec<SeatId>, ViewError>,
) -> hull_runtime::ProjectActiveWorkItem {
    hull_runtime::ProjectActiveWorkItem {
        task: TaskId::new(),
        title: "Continue project work".to_owned(),
        scope: None,
        cancellation: None,
        observed_active_seat_ids: running_seats,
        observed_active_seat_ids_coverage: Ok(()),
        recorded_running_seat_ids: Ok(Vec::new()),
        recorded_running_seat_ids_coverage: Ok(()),
        pending_obligations: Ok(hull_core::PendingWorkObligations {
            count: 1,
            owner_seat_ids: Vec::new(),
        }),
    }
}

struct StatusHarness {
    item: hull_runtime::ProjectActiveWorkItem,
    model: ProjectHomeModel,
}

impl gpui::Render for StatusHarness {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        project_home_active_work_row(0, &self.item, &self.model, cx)
    }
}

#[gpui::test]
fn waiting_work_does_not_inherit_an_owners_other_running_task(cx: &mut gpui::TestAppContext) {
    use crate::project_home::ProjectHomeSeat;
    cx.update(crate::theme::init_test_app);
    let project = hull_core::ProjectId::new();
    let mut seat = crate::view_model::fixture_snapshot(crate::view_model::CaptureState::Populated)
        .seats
        .remove(0);
    seat.project = project;
    let mut item = pending_item(Ok(Vec::new()));
    item.pending_obligations = Ok(hull_core::PendingWorkObligations {
        count: 1,
        owner_seat_ids: vec![seat.seat],
    });
    let mut model = ProjectHomeModel::new(
        crate::runtime_data::ProjectSelection::new(project, hull_core::CommandId::new()),
        "Project",
    );
    model.seats = ProjectHomeSection::Ready(vec![ProjectHomeSeat {
        view: seat,
        role: None,
        pod: None,
    }]);
    let (view, window) = cx.add_window_view(move |_, _| StatusHarness { item, model });
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("active-work-status-Waiting to start")
            .is_some()
    );
    assert!(window.debug_bounds("active-work-status-Running").is_none());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.item.observed_active_seat_ids = Err(ViewError::Unknown);
            view.item.observed_active_seat_ids_coverage = Err(ViewError::Unknown);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    assert!(
        window
            .debug_bounds("active-work-status-Waiting to start")
            .is_some()
    );
}

#[test]
fn project_recovery_pauses_only_known_pending_work_without_running_seats() {
    let issue = Some(ProjectRecoveryIssue::MissingRoot);
    let pending = pending_item(Ok(Vec::new()));
    let admitted = pending_item(Ok(vec![SeatId::new()]));
    let seat_state_unknown = pending_item(Err(ViewError::Unknown));
    let pending_issue = project_recovery_issue_for_item(&pending, issue);
    let admitted_issue = project_recovery_issue_for_item(&admitted, issue);
    let unknown_seat_issue = project_recovery_issue_for_item(&seat_state_unknown, issue);

    assert_eq!(
        active_work_status_label(&pending, pending_issue, false, None),
        "Paused"
    );
    assert_eq!(
        active_work_status_label(&admitted, admitted_issue, false, None),
        "Running"
    );
    assert_eq!(
        active_work_status_label(&admitted, admitted_issue, true, Some("5m")),
        "Running"
    );
    let recorded_seat = SeatId::new();
    let recorded_only = hull_runtime::ProjectActiveWorkItem {
        recorded_running_seat_ids: Ok(vec![recorded_seat]),
        observed_active_seat_ids: Err(ViewError::Unknown),
        ..pending_item(Err(ViewError::Unknown))
    };
    assert_eq!(
        active_work_status_label(&recorded_only, None, false, Some("5m")),
        "Running (last seen 5m ago)"
    );
    assert_eq!(
        active_work_status_label(&recorded_only, None, false, None),
        "Running (last seen time unavailable)"
    );
    assert_eq!(
        active_work_status_label(&seat_state_unknown, unknown_seat_issue, false, None),
        "Status unknown"
    );
    assert_eq!(
        active_work_status_label(&pending, None, false, None),
        "Waiting to start"
    );
    assert_eq!(
        running_seats_label(&recorded_only, |seat_id| {
            (seat_id == recorded_seat).then(|| "Builder".to_owned())
        }),
        "Builder"
    );
}

#[gpui::test]
fn active_work_colors_confirmed_statuses_and_mutes_stale_or_unknown_ones(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::for_appearance(
            gpui::WindowAppearance::Light,
            false,
        ));
        let theme = cx.hull_theme();
        let pending = pending_item(Ok(Vec::new()));
        let running = pending_item(Ok(vec![SeatId::new()]));
        let paused = Some(ProjectRecoveryIssue::MissingRoot);
        let recorded_only = hull_runtime::ProjectActiveWorkItem {
            recorded_running_seat_ids: Ok(vec![SeatId::new()]),
            ..pending_item(Ok(Vec::new()))
        };
        let unknown = pending_item(Err(ViewError::Unknown));

        assert_eq!(
            active_work_status_color(&running, None, false, cx),
            theme.status_running
        );
        assert_eq!(
            active_work_status_color(&pending, None, false, cx),
            theme.status_waiting
        );
        assert_eq!(
            active_work_status_color(&pending, paused, false, cx),
            theme.status_waiting
        );
        assert_eq!(
            active_work_status_color(&recorded_only, None, false, cx),
            theme.text_muted
        );
        assert_eq!(
            active_work_status_color(&unknown, None, false, cx),
            theme.text_muted
        );
    });
}

#[test]
fn missing_assigned_seats_add_no_active_work_metadata() {
    let item = hull_runtime::ProjectActiveWorkItem {
        observed_active_seat_ids: Ok(Vec::new()),
        observed_active_seat_ids_coverage: Ok(()),
        recorded_running_seat_ids: Err(ViewError::Unknown),
        recorded_running_seat_ids_coverage: Err(ViewError::Unknown),
        ..pending_item(Ok(Vec::new()))
    };

    assert_eq!(
        active_work_meta(
            "Scope unknown",
            "Nothing waiting",
            &running_seats_label(&item, |_| None)
        ),
        ""
    );
}

#[test]
fn pending_work_owner_name_is_shown_when_no_seat_is_running() {
    let owner = SeatId::new();
    let item = hull_runtime::ProjectActiveWorkItem {
        pending_obligations: Ok(hull_core::PendingWorkObligations {
            count: 1,
            owner_seat_ids: vec![owner],
        }),
        ..pending_item(Ok(Vec::new()))
    };

    assert_eq!(
        running_seats_label(&item, |seat_id| {
            (seat_id == owner).then(|| "Reviewer".to_owned())
        }),
        "Reviewer"
    );
}

#[test]
fn assigned_seat_names_are_deduplicated_and_disambiguated() {
    let first = SeatId::new();
    let second = SeatId::new();
    let recorded_only = SeatId::new();
    let item = hull_runtime::ProjectActiveWorkItem {
        recorded_running_seat_ids: Ok(vec![recorded_only]),
        ..pending_item(Ok(vec![first, first, second]))
    };

    assert_eq!(
        running_seats_label(&item, |seat_id| {
            if seat_id == first || seat_id == second {
                Some("Builder".to_owned())
            } else {
                Some("Not assigned".to_owned())
            }
        }),
        "Builder 1, Builder 2"
    );
}

#[test]
fn cancellation_declaration_keeps_pending_and_execution_facts_separate() {
    let seat = SeatId::new();
    let item = hull_runtime::ProjectActiveWorkItem {
        cancellation: Some(hull_core::WorkCancellationRecord {
            revision: 7,
            reason: "The requested scope is no longer needed".to_owned(),
            actor: Actor::User,
            declared_at: Timestamp::now(),
            source_task: TaskId::new(),
            source_run: RunId::new(),
            source_attempt: AttemptId::FIRST,
            evidence: Vec::new(),
            current: true,
        }),
        ..pending_item(Ok(vec![seat]))
    };

    assert_eq!(
        cancellation_declaration_label(item.cancellation.as_ref()),
        Some("Cancellation declared: The requested scope is no longer needed".to_owned())
    );
    assert_eq!(
        active_work_status_label(&item, None, false, None),
        "Running"
    );
    assert_eq!(
        pending_obligations_label(&item.pending_obligations),
        "1 waiting to start"
    );
    assert_eq!(
        running_seats_label(&item, |seat_id| {
            (seat_id == seat).then(|| "Builder".to_owned())
        }),
        "Builder"
    );
}

#[test]
fn known_local_activity_survives_unknown_other_seats() {
    let seat = SeatId::new();
    let item = hull_runtime::ProjectActiveWorkItem {
        observed_active_seat_ids: Ok(vec![seat]),
        observed_active_seat_ids_coverage: Err(ViewError::Unknown),
        recorded_running_seat_ids: Ok(vec![seat]),
        recorded_running_seat_ids_coverage: Err(ViewError::Unknown),
        ..pending_item(Ok(vec![seat]))
    };

    assert_eq!(
        active_work_status_label(&item, None, false, Some("3m")),
        "Running"
    );
    assert_eq!(
        running_seats_label(&item, |seat_id| {
            (seat_id == seat).then(|| "Builder".to_owned())
        }),
        "Builder"
    );
}
