use super::*;

use crate::runtime_data::ProjectRecoveryIssue;
use hull_core::{SeatId, TaskId, ViewError};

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
            joined_seat_id: None,
        }),
    }
}

#[test]
fn project_recovery_pauses_only_known_pending_work_without_running_seats() {
    let theme = crate::theme::Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let status = |item: &hull_runtime::ProjectActiveWorkItem,
                  issue: Option<ProjectRecoveryIssue>,
                  unconfirmed: bool,
                  age: Option<&str>| {
        active_work_status(item, issue, unconfirmed, age, &[], theme).0
    };
    let issue = Some(ProjectRecoveryIssue::MissingRoot);
    let pending = pending_item(Ok(Vec::new()));
    let admitted = pending_item(Ok(vec![SeatId::new()]));
    let seat_state_unknown = pending_item(Err(ViewError::Unknown));
    let pending_issue = project_recovery_issue_for_item(&pending, issue);
    let admitted_issue = project_recovery_issue_for_item(&admitted, issue);
    let unknown_seat_issue = project_recovery_issue_for_item(&seat_state_unknown, issue);

    assert_eq!(status(&pending, pending_issue, false, None), "Paused");
    assert_eq!(status(&admitted, admitted_issue, false, None), "Running");
    assert_eq!(
        status(&admitted, admitted_issue, true, Some("5m")),
        "Status unknown"
    );
    let recorded_seat = SeatId::new();
    let recorded_only = hull_runtime::ProjectActiveWorkItem {
        recorded_running_seat_ids: Ok(vec![recorded_seat]),
        pending_obligations: Ok(hull_core::PendingWorkObligations {
            count: 0,
            owner_seat_ids: Vec::new(),
            joined_seat_id: None,
        }),
        ..pending_item(Err(ViewError::Unknown))
    };
    assert_eq!(
        status(&recorded_only, None, false, Some("5m")),
        "Running (last seen 5m ago)"
    );
    assert_eq!(
        status(&recorded_only, None, false, None),
        "Running (last seen time unavailable)"
    );
    assert_eq!(
        status(&seat_state_unknown, unknown_seat_issue, false, None),
        "Status unknown"
    );
    assert_eq!(status(&pending, None, false, None), "Queued");
    assert_eq!(
        running_seats_label(&recorded_only, |seat_id| {
            (seat_id == recorded_seat).then(|| "Builder".to_owned())
        }),
        "Builder"
    );
    // Read into a running turn: nothing waits to be delivered, yet its recipient is known.
    let lead = SeatId::new();
    let mut joined = pending_item(Ok(Vec::new()));
    joined.pending_obligations = Ok(hull_core::PendingWorkObligations {
        count: 0,
        owner_seat_ids: Vec::new(),
        joined_seat_id: Some(lead),
    });
    assert_eq!(status(&joined, None, false, None), "Added to current work");
    assert_eq!(status(&joined, None, true, None), "Status unknown");
    assert_eq!(
        running_seats_label(&joined, |seat_id| (seat_id == lead)
            .then(|| "Lead".to_owned())),
        "Lead"
    );
}
