use super::*;
use crate::runtime_data::test_support;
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
    let (_root, _store, runtime, executor, data) = test_support::decision_runtime_fixture();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (harness, window) = test_cx.add_window_view(move |window, cx| SeatViewFocusHarness {
        view: SeatView::new(data.host_data(), target, None, window, cx).unwrap(),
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
            view.set_open_folder_prompt(true, Some(0), None, cx)
        });
        window.draw(cx).clear(cx);
    });
    assert!(
        window.debug_bounds("hull-welcome-example-0").is_none(),
        "no-project welcome must not show examples"
    );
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
            view.set_open_folder_prompt(false, Some(1), None, cx)
        });
        window.draw(cx).clear(cx);
    });
    assert!(
        window.debug_bounds("hull-welcome-example-0").is_some(),
        "loaded project shows examples"
    );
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
    assert!(
        executor
            .block_on(runtime.seat_transcript_runs(None, SeatId::HULL_LEAD))
            .unwrap()
            .is_empty(),
        "selecting an example never sends"
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
