use super::*;

#[test]
fn started_run_selects_its_seat_after_the_roster_refresh() {
    let existing_seat = AppSeat {
        id: "existing-seat".to_owned(),
        name: "Builder".to_owned(),
        current_task: None,
        pod: None,
        status: AppSeatStatus::Idle,
        age: String::new(),
        activity_detail: String::new(),
    };
    let started_seat = AppSeat {
        id: "started-seat".to_owned(),
        name: "Builder 2".to_owned(),
        current_task: Some("Ship the feature".to_owned()),
        pod: None,
        status: AppSeatStatus::Running,
        age: String::new(),
        activity_detail: String::new(),
    };

    let first_roster = [existing_seat.clone()];
    let mut started_seat_to_select = Some("started-seat".to_owned());

    assert_eq!(
        selected_seat_position(
            &first_roster,
            &mut started_seat_to_select,
            Some("existing-seat")
        ),
        None,
        "a stale roster must not select an unrelated seat"
    );
    assert_eq!(started_seat_to_select.as_deref(), Some("started-seat"));

    let refreshed_roster = [existing_seat, started_seat];
    assert_eq!(
        selected_seat_position(
            &refreshed_roster,
            &mut started_seat_to_select,
            Some("existing-seat")
        ),
        Some(1)
    );
    assert_eq!(started_seat_to_select.as_deref(), Some("started-seat"));

    assert_eq!(
        selected_seat_position(
            &refreshed_roster,
            &mut started_seat_to_select,
            Some("existing-seat")
        ),
        Some(1)
    );

    assert_eq!(
        selected_seat_position(
            &refreshed_roster,
            &mut started_seat_to_select,
            Some("existing-seat")
        ),
        Some(1),
        "subsequent refreshes keep the newly started seat selected"
    );
}

#[gpui::test]
fn right_clicking_a_project_sidebar_row_opens_its_action_menu(test_cx: &mut gpui::TestAppContext) {
    use hull_core::ProjectId;

    test_cx.update(gpui_kit::init);
    let project_id = ProjectId::from_uuid(uuid::Uuid::default());
    let (_harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = new_shortcuts_shell(window, cx);
        shell.update(cx, |shell, _| {
            shell.project_items = vec![hull_runtime::ProjectListItem {
                id: project_id,
                name: "Context menu project".to_owned(),
                root: None,
                created_at: None,
                order: 0,
                archived_at: None,
            }];
        });
        PaletteActivationHarness { shell }
    });

    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    let focus_before = window.update(|window, cx| window.focused(cx));
    let row = gpui::point(gpui::px(100.), gpui::px(180.));
    window.simulate_mouse_down(row, gpui::MouseButton::Right, gpui::Modifiers::default());
    window.simulate_mouse_up(row, gpui::MouseButton::Right, gpui::Modifiers::default());
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));

    let focus_after = window.update(|window, cx| window.focused(cx));
    assert_ne!(
        focus_after, focus_before,
        "right-click opens the same project action menu as the ellipsis button"
    );
}

#[test]
fn uncertain_project_sidebar_keeps_task_title_without_live_status_claim() {
    let seat = AppSeat {
        id: "builder".to_owned(),
        name: "Builder".to_owned(),
        current_task: Some("Resume the interrupted project task".to_owned()),
        pod: None,
        status: AppSeatStatus::Running,
        age: "7h".to_owned(),
        activity_detail: "Active 7h".to_owned(),
    };

    let unconfirmed = sidebar_seats_for_unconfirmed_status(std::slice::from_ref(&seat), true, &[]);
    assert_eq!(unconfirmed[0].status, AppSeatStatus::Unknown);
    assert_eq!(unconfirmed[0].age, "");
    assert_eq!(
        unconfirmed[0].current_task.as_deref(),
        Some("Resume the interrupted project task")
    );
    assert_eq!(unconfirmed[0].activity_detail, "Live status unconfirmed");

    let other = AppSeat {
        id: "reviewer".to_owned(),
        name: "Reviewer".to_owned(),
        current_task: None,
        pod: None,
        status: AppSeatStatus::Running,
        age: "2m".to_owned(),
        activity_detail: "Active 2m".to_owned(),
    };
    let per_seat =
        sidebar_seats_for_unconfirmed_status(&[seat, other], false, &["builder".to_owned()]);
    assert_eq!(per_seat[0].status, AppSeatStatus::Unknown);
    assert_eq!(per_seat[0].age, "");
    assert_eq!(per_seat[1].status, AppSeatStatus::Running);
    assert_eq!(per_seat[1].age, "2m");
}

#[test]
fn needs_you_rows_follow_visible_sidebar_mode_not_saved_expansion() {
    assert!(sidebar_shows_needs_you_rows(false, true, false));
    assert!(!sidebar_shows_needs_you_rows(false, false, false));
    assert!(!sidebar_shows_needs_you_rows(true, true, false));
    assert!(sidebar_shows_needs_you_rows(true, false, true));
}

#[test]
fn inbox_count_badge_is_hidden_until_a_nonzero_count_is_ready() {
    use crate::decisions::InboxCountState;

    assert_eq!(visible_inbox_count(InboxCountState::Loading), None);
    assert_eq!(visible_inbox_count(InboxCountState::Ready(0)), None);
    assert_eq!(visible_inbox_count(InboxCountState::Failed), None);
    assert_eq!(visible_inbox_count(InboxCountState::Ready(3)), Some(3));
    assert!(inbox_count_is_unknown(InboxCountState::Failed));
    assert!(!inbox_count_is_unknown(InboxCountState::Ready(0)));
}

#[test]
fn inbox_badge_counts_archived_project_membership_too() {
    let active = hull_runtime::ProjectListItem {
        id: hull_core::ProjectId::new(),
        name: "Active".into(),
        root: None,
        created_at: None,
        order: 0,
        archived_at: None,
    };
    let archived = hull_runtime::ProjectListItem {
        id: hull_core::ProjectId::new(),
        name: "Archived".into(),
        root: None,
        created_at: None,
        order: 1,
        archived_at: Some(hull_core::Timestamp::now()),
    };

    assert_eq!(
        inbox_count_project_ids(&[active.clone(), archived.clone()]),
        vec![active.id, archived.id]
    );
}

#[test]
fn long_names_ending_in_an_index_keep_the_id_visible_when_truncated() {
    let truncated = truncate_seat_name("worker-123456789012345678901", 18);
    assert_eq!(truncated.chars().count(), 18);
    assert!(truncated.contains('…'));
    assert_eq!(truncated, "worker-12…45678901");
    assert_eq!(
        truncate_seat_name("worker_123456789012345678901", 18),
        "worker_12…45678901"
    );
}

#[test]
fn long_ordinary_names_are_end_ellipsized_without_splitting_unicode() {
    let truncated = truncate_seat_name("a-very-long-display-name", 12);
    assert_eq!(truncated, "a-very-long…");
    assert_eq!(truncate_seat_name("worker-123-build", 12), "worker-123-…");
    assert_eq!(truncate_seat_name("短い名前", 24), "短い名前");
}

#[test]
fn accessibility_label_helper_preserves_full_name_and_status_details() {
    assert_eq!(
        seat_accessibility_label(
            "Review the task",
            "helper-123456",
            "Waiting",
            "Last active 2026-10-23 11:20 UTC"
        ),
        "Review the task, helper-123456, Waiting, Last active 2026-10-23 11:20 UTC"
    );
    assert_eq!(
        seat_accessibility_label("No current task", "worker", "Idle", "Never active"),
        "No current task, worker, Idle, Never active"
    );
    assert_eq!(seat_task_label(None), "No current task");
    assert_eq!(seat_task_label(Some("  ".to_owned())), "No current task");
    assert_eq!(
        seat_task_label(Some("Review task".to_owned())),
        "Review task"
    );
}
