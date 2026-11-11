use super::*;

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises retained Inbox content through a real Runtime outage and mounted refresh."
)]
fn keyboard_header_refresh_keeps_loaded_inbox_rows_after_runtime_failure(
    cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::{RuntimeProjectData, test_support};
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode, Store};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("inbox-stale-refresh.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Inbox stale refresh test".into(),
            root: root.path().to_owned(),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Inbox stale refresh test",
    );
    let question = test_support::create_routed_question(&data);
    let decision_id = question.answer.decision;
    let view_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let view_for_window = view_slot.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            DecisionsView::new(
                data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Inbox view");

    let wait_for_status = |window: &mut gpui::VisualTestContext, expected| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            executor.block_on(async {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            });
            window.run_until_parked();
            let actual = window.update(|_, cx| view.read(cx).state.status);
            if actual == expected {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Inbox load did not settle: expected {expected:?}, got {actual:?}"
            );
        }
    };
    wait_for_status(window, crate::decisions::InboxStatus::Ready);
    let initial = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.state
                .rows
                .iter()
                .any(|row| row.request.id == decision_id),
            view.state.selected,
        )
    });
    assert!(
        initial.0,
        "the real Runtime decision should load into Inbox"
    );
    assert_eq!(initial.1, Some(decision_id));
    window.update(|window, cx| {
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    window.simulate_input("row answer draft");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_decision(Some(project), decision_id, window, cx);
            assert_eq!(view.editor_decision, Some(decision_id));
            assert!(view.inbox_voice_can_toggle(window));
            assert_eq!(view.editor.read(cx).value(), "row answer draft");
            assert_eq!(view.state.draft, "row answer draft");
        });
    });

    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("stop isolated Runtime after loading Inbox");
    let header_focus = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.blur(cx);
        // Root's Tab binding needs a focused dispatch path. Enter the first real
        // rendered tab stop before exercising keyboard traversal through Root.
        window.focus_next(cx);
        window.focused(cx).expect("Inbox header has a tab stop")
    });
    // Identify the rendered Refresh handle, then start from the same row entry
    // used by Cmd-I. Reaching Refresh must not depend on programmatically
    // focusing the header, which hid the old closed detail cycle.
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.focus(window, cx));
        window.draw(cx).clear(cx);
        // GPUI tests have no platform frame loop to deliver this focus callback.
        assert!(
            window.simulate_next_frame(cx) > 0,
            "entering Inbox should schedule the selected row focus"
        );
    });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(view.read(cx).row_focus_handle.is_focused(window));
    });
    let mut reverse_path = Vec::new();
    for _ in 0..16 {
        window.simulate_keystrokes("shift-tab");
        let focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.focused(cx).expect("reverse Tab retains focus")
        });
        assert!(
            !reverse_path.contains(&focused),
            "reverse Tab trapped focus before Refresh"
        );
        let reached_header = focused == header_focus;
        reverse_path.push(focused);
        if reached_header {
            break;
        }
    }
    window.update(|window, _cx| {
        assert!(
            header_focus.is_focused(window),
            "Refresh must be reachable from the selected row"
        );
    });
    let enter = gpui::Keystroke::parse("enter").expect("Enter parses");
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    window.update(|_, cx| {
        let inbox = view.read(cx);
        assert!(
            inbox.confirmation.is_none()
                && inbox.state.answer_status.is_none()
                && !inbox.state.answer_in_flight,
            "Enter on Refresh must not invoke Accept: answer status {:?}, in flight {}",
            inbox.state.answer_status,
            inbox.state.answer_in_flight,
        );
    });
    wait_for_status(window, crate::decisions::InboxStatus::Failed);

    let failed = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.state
                .rows
                .iter()
                .any(|row| row.request.id == decision_id),
            view.state.selected,
            view.list_load_message(),
        )
    });
    assert!(failed.0, "a failed refresh must retain the last loaded row");
    assert_eq!(failed.1, Some(decision_id));
    assert_eq!(
        failed.2,
        Some("Could not refresh Inbox. Showing your last loaded items.")
    );
    let visible_buttons = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter(|snapshot| snapshot.role() == Some(gpui::Role::Button))
            .filter_map(|snapshot| snapshot.label().map(str::to_owned))
            .collect::<Vec<_>>()
    });
    assert!(
        visible_buttons.iter().any(|label| label == "Refresh inbox"),
        "the header Refresh action remains keyboard-accessible after a failed refresh"
    );
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Covers scoped direct navigation, answer submission, and refreshed read-only state."
)]
async fn direct_decisions_answer_only_while_waiting_and_refresh_after_answer(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::{RuntimeProjectData, test_support};
    use hull_core::{CommandId, DecisionState, ProjectId};
    use hull_runtime::{DecisionInboxFilter, Runtime, RuntimeCommand, Store};
    use std::time::{Duration, Instant};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("direct-decision-answer.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Direct decision answer test".into(),
            root: root.path().to_owned(),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Direct decision answer test",
    );
    let waiting_answer = test_support::create_routed_question(&data);
    let waiting_id = waiting_answer.answer.decision;
    let answered_input = test_support::create_routed_question(&data);
    let answered_id = answered_input.answer.decision;
    executor
        .block_on(data.answer_decision(answered_input))
        .expect("prepare an answered direct decision");

    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(data, DecisionInboxFilter::InProgressElsewhere, window, cx)
    });

    macro_rules! wait_until {
        ($description:expr, $predicate:expr) => {{
            let predicate = $predicate;
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if window.update(|_, cx| predicate(view.read(cx))) {
                    break;
                }
                assert!(Instant::now() < deadline, "{}", $description);
                window.executor().timer(Duration::from_millis(10)).await;
                window.run_until_parked();
            }
        }};
    }

    wait_until!(
        "the initial filtered Inbox did not settle",
        |view: &DecisionsView| { view.state.status == crate::decisions::InboxStatus::Ready }
    );
    assert!(window.update(|_, cx| view.read(cx).state.rows.is_empty()));

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_decision(Some(project), answered_id, window, cx);
        });
        window.draw(cx).clear(cx);
    });
    wait_until!(
        "the answered direct detail did not load",
        |view: &DecisionsView| {
            view.state.direct_detail_id() == Some(answered_id)
                && view.direct_decision_loading.is_none()
                && view
                    .state
                    .selected()
                    .is_some_and(|snapshot| snapshot.request.id == answered_id)
        }
    );
    window.update(|_, cx| {
        let view = view.read(cx);
        let selected = view.state.selected().expect("answered direct snapshot");
        assert_eq!(selected.request.scope.project(), project);
        assert_eq!(selected.request.state, DecisionState::Answered);
        assert!(!view.state.can_answer());
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("stale answer draft", window, cx);
            });
            view.open_decision(Some(project), waiting_id, window, cx);
            assert_eq!(view.editor.read(cx).value(), "");
        });
        window.draw(cx).clear(cx);
    });
    wait_until!(
        "the waiting direct detail did not load",
        |view: &DecisionsView| {
            view.state.direct_detail_id() == Some(waiting_id)
                && view.direct_decision_loading.is_none()
                && view
                    .state
                    .selected()
                    .is_some_and(|snapshot| snapshot.request.id == waiting_id)
        }
    );
    window.update(|window, cx| {
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    window.simulate_input("direct answer draft");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.editor_decision, Some(waiting_id));
            assert!(view.inbox_voice_can_toggle(window));
            assert_eq!(view.editor.read(cx).value(), "direct answer draft");
            assert_eq!(view.state.draft, "direct answer draft");
        });
    });
    window.update(|_, cx| {
        let view = view.read(cx);
        let selected = view.state.selected().expect("waiting direct snapshot");
        assert_eq!(selected.request.scope.project(), project);
        assert_eq!(selected.request.state, DecisionState::Open);
        assert_eq!(
            view.direct_decision_target,
            Some((Some(project), waiting_id))
        );
        assert!(view.state.can_answer());
        assert_eq!(view.state.rows.len(), 0);
        assert!(view.state.next.is_none());
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select_answer_choice(waiting_id, 0, window, cx);
            view.answer_selected_choice(window, cx);
        });
    });
    wait_until!(
        "the answer and direct-detail refresh did not settle",
        |view: &DecisionsView| {
            view.state.status == crate::decisions::InboxStatus::Ready
                && view.state.pending_answer.is_none()
                && !view.state.answer_in_flight
                && view.direct_decision_loading.is_none()
                && view.state.selected().is_some_and(|snapshot| {
                    snapshot.request.id == waiting_id
                        && snapshot.request.state == DecisionState::Answered
                })
        }
    );
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(!view.state.can_answer());
        assert!(view.state.answer_confirmation.is_some());
        assert_eq!(view.state.rows.len(), 0);
        assert!(view.state.next.is_none());
    });
}

#[gpui::test]
fn snoozing_a_question_displays_and_edits_only_the_next_questions_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::RuntimeProjectData;
    use hull_core::ProjectId;
    use hull_runtime::{DecisionInboxFilter, Runtime, Store};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().expect("snooze draft directory");
    let runtime = Runtime::new(
        Store::open(root.path().join("draft.sqlite")).expect("snooze draft store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("snooze draft runtime");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("snooze draft executor");
    let project = ProjectId::new();
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Draft review");
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });
    let (first_id, second_id, microphone) = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (dictation, microphone) =
                crate::dictation::tests::recording_fixture(view.editor.clone(), window, cx);
            view.dictation = dictation;
            let (mut first, _) = crate::decisions::test_support::fixture();
            let (mut second, _) = crate::decisions::test_support::fixture();
            first.request.scope =
                hull_core::Scope::new(project, None, None).expect("question scope");
            second.request.scope = first.request.scope;
            let (first_id, second_id) = (first.request.id, second.request.id);
            view.state.rows = vec![first, second];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.select(second_id, window, cx);
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
            (first_id, second_id, microphone)
        })
    });
    window.simulate_input("Second answer");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select(first_id, window, cx);
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.simulate_input("First answer");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.dictation
                .update(cx, |dictation, cx| dictation.begin(cx));
            assert!(*microphone.capturing.borrow());
            view.row_focus_handle.focus(window, cx);
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("h");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(!*microphone.capturing.borrow());
            view.dictation
                .update(cx, |dictation, cx| dictation.stop(cx));
            assert_eq!(view.state.selected, Some(second_id));
            assert_eq!(view.editor_decision, Some(second_id));
            assert_eq!(view.editor.read(cx).value(), "Second answer");
            assert_eq!(view.state.draft, "Second answer");
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("Second answer edited");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let undo = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| snapshot.label() == Some("Undo snooze"))
            .expect("accessible undo action")
            .bounds()
    });
    window.simulate_click(undo.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "First answer");
            view.select(second_id, window, cx);
            assert_eq!(view.state.draft, "Second answer edited");
        });
    });
}
