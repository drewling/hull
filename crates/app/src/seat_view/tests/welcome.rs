use super::*;
use crate::runtime_data::test_support;
use gpui::px;
use hull_core::SeatId;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The same mounted welcome covers unknown, empty and populated projects and draft safety."
)]
async fn welcome_examples_fill_a_draft_without_sending_or_overwriting(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let mut runtime_host = test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = test_support::create_host_project(&runtime_host);
    let host = data.host_data();
    let reopened_host = host.clone();
    let read_host = host.clone();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (harness, window) = test_cx.add_window_view(move |window, cx| SeatViewFocusHarness {
        view: SeatView::new(host, target, None, window, cx).unwrap(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window
        .condition(&view, |view, cx| {
            view.transcript.read(cx).is_empty_hull_chat()
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window.debug_bounds("hull-welcome-example-0").is_none(),
        "unknown project state must not show examples"
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_open_folder_prompt(true, Some(0), cx)
        });
        window.draw(cx).clear(cx);
    });
    assert!(
        window.debug_bounds("hull-welcome-example-0").is_none(),
        "no-project welcome must not show examples"
    );
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.set_away(true, cx));
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let badge = snapshots
            .iter()
            .find(|item| item.label() == Some("Away is on"))
            .expect("Away remains visible in an empty chat");
        let title = snapshots
            .iter()
            .find(|item| item.label() == Some("Welcome to Hull"))
            .expect("welcome title");
        assert!(
            badge.bounds().bottom() <= title.bounds().top(),
            "Away is above the title"
        );
        view.update(cx, |view, cx| view.set_away(false, cx));
    });
    window.simulate_resize(gpui::size(px(1280.), px(800.)));
    window.update(|window, _| {
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Open folder")),
            "Open folder stays available"
        );
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_open_folder_prompt(false, Some(1), cx)
        });
        window.draw(cx).clear(cx);
    });
    assert!(
        window.debug_bounds("hull-welcome-example-0").is_some(),
        "loaded project shows examples"
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.transcript
                .update(cx, |transcript, cx| transcript.open_find(window, cx))
        });
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Find in loaded messages")),
            "find remains reachable in an empty chat"
        );
        view.update(cx, |view, cx| {
            view.transcript
                .update(cx, |transcript, cx| transcript.close_find(window, cx))
        });
        window.draw(cx).clear(cx);
    });
    assert!(
        window.debug_bounds("hull-welcome-example-0").is_some(),
        "closing find restores welcome"
    );
    window.simulate_resize(gpui::size(gpui::px(760.0), gpui::px(442.0)));
    window.update(|window, cx| window.blur(cx));
    let mut focused = false;
    for _ in 0..20 {
        window.update(|window, cx| window.focus_next(cx));
        focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Review priorities: What needs my attention?")
                        && item.focused() == Some(true)
                })
        });
        if focused {
            break;
        }
    }
    assert!(focused, "example is keyboard reachable");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let example = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Review priorities: What needs my attention?"))
            .expect("focused example");
        assert!(
            example.visible() && example.bounds().bottom() <= gpui::px(442.0),
            "focused example must be fully visible: {:?}",
            example.bounds()
        );
    });
    window.simulate_resize(gpui::size(gpui::px(400.0), gpui::px(442.0)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.read(cx)
            .welcome_scroll
            .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
        window.focus_next(cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let second = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Project overview: Summarise my projects"))
            .expect("second example");
        assert_eq!(second.focused(), Some(true));
        assert!(
            second.visible() && second.bounds().bottom() <= gpui::px(442.0),
            "wrapped focused example must be visible: {:?}",
            second.bounds()
        );
        window.focus_prev(cx);
        window.draw(cx).clear(cx);
    });
    let enter = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    window.run_until_parked();
    window.update(|window, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "What needs my attention?");
        assert!(view.editor.read(cx).focus_handle(cx).is_focused(window));
        window.draw(cx).clear(cx);
    });
    assert!(
        window.debug_bounds("hull-welcome-example-0").is_none(),
        "an existing draft must not be overwritten"
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor
                .update(cx, |editor, cx| editor.set_value("", window, cx))
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(900.0)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let second = window
        .debug_bounds("hull-welcome-example-1")
        .expect("examples return after clearing draft");
    window.simulate_click(second.center(), Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "Summarise my projects"
        )
    });
    let (reopened, reopened_window) =
        test_cx.add_window_view(move |window, cx| SeatViewFocusHarness {
            view: SeatView::new(reopened_host, target, None, window, cx).unwrap(),
        });
    reopened_window.update(|_, cx| {
        assert_eq!(
            reopened.read(cx).view.read(cx).editor.read(cx).value(),
            "Summarise my projects",
            "selected example survives reopening"
        );
    });
    assert!(
        read_host
            .load_seat_transcript_runs(target)
            .await
            .unwrap()
            .is_empty(),
        "selecting an example never sends"
    );
    test_support::shutdown_test_host(&mut runtime_host);
}
