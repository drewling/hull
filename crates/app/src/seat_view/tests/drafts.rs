use super::*;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises the same composer across three targets and recreation"
)]
fn navigating_between_host_and_projects_restores_each_draft_after_recreation(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let first_project = hull_core::ProjectId::new();
    let second_project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let first = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        first_project,
        "First",
        directory.path().to_owned(),
    );
    let second = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        second_project,
        "Second",
        directory.path().to_owned(),
    );
    let host_target = SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::HULL_LEAD,
    };
    let first_target = SeatViewTarget {
        project: Some(first_project),
        seat: seat_id,
    };
    let second_target = SeatViewTarget {
        project: Some(second_project),
        seat: seat_id,
    };
    let mut first_seat = seat_view_with_route(ViewAvailability::Available(None));
    first_seat.project = first_project;
    first_seat.seat = seat_id;
    let mut second_seat = first_seat.clone();
    second_seat.project = second_project;
    let preferences = directory.path().join("preferences.json");
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            first.host_data(),
            host_target,
            None,
            preferences.clone(),
            window,
            cx,
        )
    });
    window.update(|window, cx| view.read(cx).editor.focus_handle(cx).focus(window, cx));
    window.simulate_input("host draft");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(
                first.host_data(),
                first_target,
                Some((first.clone(), first_seat.clone())),
                window,
                cx,
            )
            .unwrap();
            assert_eq!(view.editor.read(cx).value(), "");
            view.editor.focus_handle(cx).focus(window, cx);
        })
    });
    window.simulate_input("first draft");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(
                second.host_data(),
                second_target,
                Some((second.clone(), second_seat.clone())),
                window,
                cx,
            )
            .unwrap();
            assert_eq!(view.editor.read(cx).value(), "");
            view.editor.focus_handle(cx).focus(window, cx);
        })
    });
    window.simulate_input("second draft");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(
                first.host_data(),
                first_target,
                Some((first.clone(), first_seat.clone())),
                window,
                cx,
            )
            .unwrap();
            assert_eq!(view.editor.read(cx).value(), "first draft");
            view.set_target(first.host_data(), host_target, None, window, cx)
                .unwrap();
            assert_eq!(view.editor.read(cx).value(), "host draft");
        })
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let run = RunId::new();
            view.record_pending_sent_draft(host_target, run, "host draft".to_owned());
            view.apply_run_transition(host_target, run, RunState::Completed, cx);
        })
    });
    window.run_until_parked();
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences,
            Some(directory.path()),
            None,
            hull_core::SeatId::HULL_LEAD,
        )
        .unwrap(),
        None,
        "successful completion clears the persisted submitted draft"
    );
    drop(view);
    let (reopened, reopened_window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            second.host_data(),
            second_target,
            Some((second.clone(), second_seat.clone())),
            preferences.clone(),
            window,
            cx,
        )
    });
    reopened_window
        .update(|_, cx| assert_eq!(reopened.read(cx).editor.read(cx).value(), "second draft"));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[allow(clippy::too_many_lines)] // Covers typing, seat isolation, relaunch, and the failed history path together.
async fn seat_composer_draft_survives_relaunch_when_transcript_history_fails(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Draft proof",
        directory.path().to_path_buf(),
    );
    let mut seat = seat_view_with_route(ViewAvailability::Available(None));
    seat.project = project;
    seat.seat = seat_id;
    // Enable the latest-run history lookup for the seat.
    seat.current_run = ViewAvailability::Available(None);
    let preferences_path = directory.path().join("preferences.json");
    assert!(!preferences_path.exists());
    // This local preview prefix persists through real typing without requesting seat control.
    let draft_text = "/context";

    let (first_view, first_window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            preferences_path.clone(),
            window,
            cx,
        )
    });
    first_window.update(|window, cx| {
        first_view
            .read(cx)
            .editor
            .focus_handle(cx)
            .focus(window, cx);
    });
    first_window.simulate_input(draft_text);
    assert!(
        preferences_path.exists(),
        "typing the first draft creates preferences.json"
    );
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences_path,
            Some(directory.path()),
            Some(project),
            seat_id,
        )
        .unwrap()
        .as_deref(),
        Some(draft_text),
        "typing in the seat composer writes the existing preferences file"
    );
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences_path,
            Some(directory.path()),
            Some(project),
            hull_core::SeatId::new(),
        )
        .unwrap(),
        None,
        "drafts are isolated by seat"
    );

    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences_path,
            Some(directory.path()),
            Some(hull_core::ProjectId::new()),
            seat_id,
        )
        .unwrap(),
        None,
        "drafts are isolated by project"
    );
    drop(first_view);
    tokio_runtime
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    drop(tokio_runtime);
    // Dropping the test executor makes the reopened transcript page read fail predictably.
    let mut reopened_seat = seat.clone();
    reopened_seat.current_run = ViewAvailability::Available(Some(RunId::new()));
    let (reopened_view, reopened_window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), reopened_seat.clone())),
            preferences_path.clone(),
            window,
            cx,
        )
    });
    reopened_window
        .condition(&reopened_view, |view, cx| {
            crate::transcript::tests::has_load_error(view.transcript.read(cx))
        })
        .await;
    reopened_window.update(|_, cx| {
        let view = reopened_view.read(cx);
        assert_eq!(view.editor.read(cx).value(), draft_text);
    });
}

#[gpui::test]
fn seat_composer_reports_draft_persistence_failures(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Draft errors",
        directory.path().to_path_buf(),
    );
    let mut seat = seat_view_with_route(ViewAvailability::Available(None));
    seat.project = project;
    seat.seat = seat_id;
    let preferences_path = directory.path().join("preferences.json");
    std::fs::create_dir(&preferences_path).unwrap();

    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            preferences_path,
            window,
            cx,
        )
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            view.read(cx).composer_error.as_deref(),
            Some(DRAFT_LOAD_ERROR),
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| {
                    snapshot.role() == Some(gpui::Role::Status)
                        && snapshot.label() == Some(DRAFT_LOAD_ERROR)
                })
        );
        view.read(cx).editor.focus_handle(cx).focus(window, cx);
    });
    window.simulate_input("keep this draft");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            view.read(cx).composer_error.as_deref(),
            Some(DRAFT_SAVE_ERROR),
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| {
                    snapshot.role() == Some(gpui::Role::Status)
                        && snapshot.label() == Some(DRAFT_SAVE_ERROR)
                })
        );
        assert_eq!(view.read(cx).editor.read(cx).value(), "keep this draft");
    });

    tokio_runtime
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "This verifies that scratch stores with shared IDs do not share composer drafts."
)]
fn seat_composer_drafts_do_not_cross_data_directories(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let first_data_dir = root.path().join("scratch-one");
    let second_data_dir = root.path().join("scratch-two");
    std::fs::create_dir_all(&first_data_dir).unwrap();
    std::fs::create_dir_all(&second_data_dir).unwrap();
    let first_runtime = Runtime::new(
        Store::open(first_data_dir.join("hull.sqlite")).unwrap(),
        first_data_dir.join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let second_runtime = Runtime::new(
        Store::open(second_data_dir.join("hull.sqlite")).unwrap(),
        second_data_dir.join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let first_data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        first_runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Scratch one",
        first_data_dir.clone(),
    );
    let second_data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        second_runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Scratch two",
        second_data_dir.clone(),
    );
    let mut seat = seat_view_with_route(ViewAvailability::Available(None));
    seat.project = project;
    seat.seat = seat_id;
    let preferences_path = root.path().join("shared-preferences/preferences.json");
    let draft_text = "only in scratch one";

    let (first_view, first_window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            first_data.host_data(),
            target,
            Some((first_data.clone(), seat.clone())),
            preferences_path.clone(),
            window,
            cx,
        )
    });
    first_window.simulate_input(draft_text);
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences_path,
            Some(&first_data_dir),
            Some(project),
            seat_id,
        )
        .unwrap()
        .as_deref(),
        Some(draft_text)
    );
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences_path,
            Some(&second_data_dir),
            Some(project),
            seat_id,
        )
        .unwrap(),
        None,
        "the same project and seat IDs in a separate data directory have no saved draft"
    );

    let (second_view, second_window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            second_data.host_data(),
            target,
            Some((second_data.clone(), seat.clone())),
            preferences_path.clone(),
            window,
            cx,
        )
    });
    second_window.update(|_, cx| {
        assert_eq!(second_view.read(cx).editor.read(cx).value(), "");
    });

    drop(first_view);
    drop(second_view);
    tokio_runtime
        .block_on(first_runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    tokio_runtime
        .block_on(second_runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

fn seat_view_with_route(route: ViewAvailability<Option<String>>) -> RuntimeSeatView {
    use hull_core::{ExecutionState, LastActivity, SeatAttention, UsageSubject, UsageTotals};
    let seat = hull_core::SeatId::new();
    RuntimeSeatView {
        project: hull_core::ProjectId::new(),
        seat,
        pod: ViewAvailability::Unknown,
        display_name: "Seat".into(),
        execution: ExecutionState::Idle,
        attention: SeatAttention::None,
        current_task: ViewAvailability::Available(None),
        current_run: ViewAvailability::Available(None),
        route_label: route,
        last_activity: LastActivity::Unknown,
        usage: UsageTotals::empty(UsageSubject::Seat(seat)),
    }
}

#[gpui::test]
async fn hull_draft_survives_remount_without_a_project(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = hull_core::ProjectId::new();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project,
        "test",
        directory.path().to_path_buf(),
    )
    .host_data();
    let target = SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::HULL_LEAD,
    };
    let path = directory.path().join("preferences.json");
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.clone(),
            target,
            None,
            path.clone(),
            window,
            cx,
        )
    });
    window.simulate_input("draft for Hull");
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &path,
            Some(directory.path()),
            None,
            target.seat
        )
        .unwrap()
        .as_deref(),
        Some("draft for Hull")
    );
    drop(view);
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.clone(),
            target,
            None,
            path.clone(),
            window,
            cx,
        )
    });
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value().as_str(),
            "draft for Hull"
        )
    });
    assert!(
        !SeatViewTarget {
            project: None,
            seat: hull_core::SeatId::new()
        }
        .is_valid()
    );
    assert!(
        !SeatViewTarget {
            project: Some(project),
            seat: hull_core::SeatId::HULL_LEAD
        }
        .is_valid()
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises completion of a retained view after the same seat is reopened"
)]
fn completing_a_hidden_send_preserves_the_reopened_seats_newer_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let seat = seat_view_with_route(ViewAvailability::Available(None));
    let target = SeatViewTarget {
        project: Some(seat.project),
        seat: seat.seat,
    };
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        seat.project,
        "Project",
        directory.path().to_owned(),
    );
    let preferences = directory.path().join("preferences.json");
    let (retained, retained_window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            preferences.clone(),
            window,
            cx,
        )
    });
    retained_window
        .update(|window, cx| retained.read(cx).editor.focus_handle(cx).focus(window, cx));
    retained_window.simulate_input("submitted message");
    let run = RunId::new();
    retained_window.update(|_, cx| {
        retained.update(cx, |view, _| {
            view.record_pending_sent_draft(target, run, "submitted message".into());
        })
    });
    let reopened = retained_window.update(|window, cx| {
        cx.new(|cx| {
            SeatView::new_with_draft_preferences_path(
                data.host_data(),
                target,
                Some((data.clone(), seat.clone())),
                preferences.clone(),
                window,
                cx,
            )
        })
    });
    retained_window.update(|window, cx| {
        reopened.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("a newer draft", window, cx);
                cx.emit(gpui_component::input::InputEvent::Change);
            });
        })
    });
    retained_window.run_until_parked();
    retained_window.update(|_, cx| {
        retained.update(cx, |view, cx| {
            view.apply_run_transition(target, run, RunState::Completed, cx);
        })
    });
    retained_window.run_until_parked();
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences,
            Some(directory.path()),
            target.project,
            target.seat,
        )
        .unwrap()
        .as_deref(),
        Some("a newer draft")
    );
    retained_window
        .update(|_, cx| assert_eq!(reopened.read(cx).editor.read(cx).value(), "a newer draft"));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
