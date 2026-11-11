use super::*;

struct EmptyHostHarness;

#[gpui::test]
async fn empty_hull_prompt_fills_draft_without_sending(test_cx: &mut gpui::TestAppContext) {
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
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "Fixture",
        directory.path().to_owned(),
    );
    let target = SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            None,
            directory.path().join("preferences.json"),
            window,
            cx,
        )
    });
    window
        .condition(&view, |view, cx| view.transcript.read(cx).is_empty())
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = window.debug_bounds("hull-prompt-projects").unwrap();
    window.simulate_click(bounds.center(), Modifiers::default());
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "Summarize my projects");
        assert!(!view.composer_sending);
        assert!(view.transcript.read(cx).is_empty());
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn shift_enter_keeps_a_multiline_hull_draft_without_sending(test_cx: &mut gpui::TestAppContext) {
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
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "Fixture",
        directory.path().to_owned(),
    );
    let target = SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::HULL_LEAD,
    };
    let preferences = directory.path().join("preferences.json");
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            None,
            preferences.clone(),
            window,
            cx,
        )
    });
    window.update(|window, cx| view.read(cx).editor.focus_handle(cx).focus(window, cx));
    window.simulate_input("first line");
    window.simulate_keystrokes("shift-enter");
    window.simulate_input("second line");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "first line\nsecond line");
        assert!(view.composer_error.is_none());
        assert!(!view.composer_sending);
    });
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences,
            Some(directory.path()),
            None,
            target.seat,
        )
        .unwrap()
        .as_deref(),
        Some("first line\nsecond line")
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

impl Render for EmptyHostHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[gpui::test]
fn host_view_rejects_project_scoped_and_unmatched_targets(test_cx: &mut gpui::TestAppContext) {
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
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "Fixture",
    );
    let _ = test_cx.add_window_view(|window, cx| {
        for target in [
            SeatViewTarget {
                project: None,
                seat: hull_core::SeatId::new(),
            },
            SeatViewTarget {
                project: Some(hull_core::ProjectId::new()),
                seat: hull_core::SeatId::HULL_LEAD,
            },
        ] {
            assert!(SeatView::new(data.host_data(), target, None, window, cx).is_err());
        }
        EmptyHostHarness
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
