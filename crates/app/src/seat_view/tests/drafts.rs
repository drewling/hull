use super::*;

#[gpui::test]
async fn seat_composer_draft_survives_relaunch_when_transcript_history_fails(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = tokio_runtime
        .block_on(Runtime::open_local(directory.path()))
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
    let mut seat = seat_view_with_route(Ok(None));
    seat.project = project;
    seat.seat = seat_id;
    // Enable the latest-run history lookup for the seat.
    seat.current_run = Ok(None);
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
            None,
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
        .as_ref()
        .map(|draft| draft.text.as_str()),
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
    reopened_seat.current_run = Ok(Some(RunId::new()));
    let (reopened_view, reopened_window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), reopened_seat.clone())),
            preferences_path.clone(),
            None,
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
fn seat_composer_drafts_do_not_cross_data_directories(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let first_data_dir = root.path().join("scratch-one");
    let second_data_dir = root.path().join("scratch-two");
    std::fs::create_dir_all(&first_data_dir).unwrap();
    std::fs::create_dir_all(&second_data_dir).unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let first_runtime = tokio_runtime
        .block_on(Runtime::open_local(&first_data_dir))
        .unwrap();
    let second_runtime = tokio_runtime
        .block_on(Runtime::open_local(&second_data_dir))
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
    let mut seat = seat_view_with_route(Ok(None));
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
            None,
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
        .as_ref()
        .map(|draft| draft.text.as_str()),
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
            None,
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

#[gpui::test]
async fn scheduled_draft_keeps_intent_across_remount_and_clears_with_text(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(Runtime::open_local(directory.path()))
        .unwrap();
    let seat = seat_view_with_route(Ok(None));
    let target = SeatViewTarget {
        project: Some(seat.project),
        seat: seat.seat,
    };
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        seat.project,
        "project",
        directory.path().to_path_buf(),
    );
    let path = directory.path().join("preferences.json");
    let (first, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            path.clone(),
            None,
            window,
            cx,
        )
    });
    window.update(|window, cx| {
        first.update(cx, |view, cx| view.set_project_lead(Some(true), cx));
        window.draw(cx).clear(cx);
    });
    let picker = window.update(|_, cx| first.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    let schedule = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Schedule"))
            .expect("schedule control")
            .bounds()
    });
    window.simulate_click(schedule.center(), gpui::Modifiers::default());
    window.update(|_, cx| assert!(first.read(cx).schedule_selected));
    window.simulate_click(schedule.center(), gpui::Modifiers::default());
    window.update(|_, cx| assert!(!first.read(cx).schedule_selected));
    window.simulate_click(schedule.center(), gpui::Modifiers::default());
    window.update(|_, cx| assert!(first.read(cx).schedule_selected));
    window.update(|window, cx| first.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Run this tomorrow");
    let saved = crate::voice_preferences::load_seat_composer_draft(
        &path,
        Some(directory.path()),
        target.project,
        target.seat,
    )
    .unwrap()
    .unwrap();
    assert_eq!(saved.text, "Run this tomorrow");
    assert!(saved.schedule);
    drop(first);
    let (reopened, window) = super::add_rooted_seat(test_cx, |window, cx| {
        cx.new(|cx| {
            SeatView::new_with_draft_preferences_path(
                data.host_data(),
                target,
                Some((data.clone(), seat.clone())),
                path.clone(),
                None,
                window,
                cx,
            )
        })
    });
    window.update(|window, cx| {
        reopened.update(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value().as_str(), "Run this tomorrow");
            assert!(view.schedule_selected);
            assert!(
                view.schedule_block_reason()
                    .unwrap()
                    .contains("Can't confirm")
            );
            view.send_message(cx);
            assert!(!view.composer_sending);
            assert_eq!(view.editor.read(cx).value().as_str(), "Run this tomorrow");
            view.set_project_lead(Some(false), cx);
            assert!(
                view.schedule_block_reason()
                    .unwrap()
                    .contains("project lead")
            );
        });
        window.draw(cx).clear(cx);
    });
    super::settle_toasts(window);
    let run_now = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| item.label()
            == Some("This scheduled message needs a project lead. Choose Run now.")));
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Schedule"))
        );
        snapshots
            .iter()
            .find(|item| item.label() == Some("Run now"))
            .expect("explicit conversion action")
            .bounds()
    });
    window.simulate_click(run_now.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        reopened.update(cx, |view, cx| {
            assert_eq!(view.schedule_block_reason(), None);
            assert_eq!(view.editor.read(cx).value().as_str(), "Run this tomorrow");
            view.focus_composer(window, cx);
        })
    });
    let saved = crate::voice_preferences::load_seat_composer_draft(
        &path,
        Some(directory.path()),
        target.project,
        target.seat,
    )
    .unwrap()
    .unwrap();
    assert!(!saved.schedule, "explicit conversion persists");
    window.simulate_keystrokes("cmd-a backspace");
    window.run_until_parked();
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &path,
            Some(directory.path()),
            target.project,
            target.seat
        )
        .unwrap(),
        None
    );
}

fn seat_view_with_route(route: Result<Option<String>, ViewError>) -> RuntimeSeatView {
    use hull_core::{ExecutionState, LastActivity, SeatAttention, UsageSubject, UsageTotals};
    let seat = hull_core::SeatId::new();
    RuntimeSeatView {
        project: hull_core::ProjectId::new(),
        seat,
        pod: None,
        display_name: "Seat".into(),
        icon: None,
        execution: ExecutionState::Idle,
        attention: SeatAttention::None,
        current_task: Ok(None),
        current_run: Ok(None),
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
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(Runtime::open_local(directory.path()))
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
        seat: data.hull_seat_id(),
    };
    let path = directory.path().join("preferences.json");
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.clone(),
            target,
            None,
            path.clone(),
            None,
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
        .as_ref()
        .map(|draft| draft.text.as_str()),
        Some("draft for Hull")
    );
    drop(view);
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.clone(),
            target,
            None,
            path.clone(),
            None,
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
        .is_valid(data.hull_seat_id())
    );
    assert!(
        !SeatViewTarget {
            project: Some(project),
            seat: data.hull_seat_id()
        }
        .is_valid(data.hull_seat_id())
    );
    let alternate = hull_core::SeatId::new();
    assert!(
        SeatViewTarget {
            project: None,
            seat: alternate
        }
        .is_valid(alternate)
    );
    assert!(
        !SeatViewTarget {
            project: None,
            seat: data.hull_seat_id()
        }
        .is_valid(alternate)
    );
}
