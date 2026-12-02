use super::*;
use crate::runtime_data::{RuntimeProjectData, test_support};
use hull_core::{DecisionActivityKind, DecisionState};

#[test]
fn definitive_answer_rejection_keeps_draft_and_restores_editing_after_refresh() {
    let (snapshot, input) = crate::decisions::test_support::fixture();
    let decision = snapshot.request.id;
    let mut state = crate::decisions::InboxState::default();
    state.rows = vec![snapshot];
    state.selected = Some(decision);
    state.status = crate::decisions::InboxStatus::Ready;
    state.draft = "Keep this draft for the refreshed question".into();

    assert!(state.begin_answer(input.clone()));
    assert!(state.finish_rejected_answer(
        input.answer.command,
        hull_runtime::AnswerRejection::QuestionChanged
    ));
    assert!(state.pending_answer.is_none());
    assert_eq!(state.draft, "Keep this draft for the refreshed question");
    assert!(!state.can_answer());

    state.status = crate::decisions::InboxStatus::Ready;
    assert!(state.can_answer());
    assert_eq!(state.draft, "Keep this draft for the refreshed question");
}

#[gpui::test]
async fn inbox_segments_switch_with_arrows_without_changing_tab_or_enter(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) = test_support::local_project_fixture();
    let mounted = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = mounted.clone();
    let (_root_view, window) = test_cx.add_window_view(move |window, cx| {
        let view =
            cx.new(|cx| DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = mounted.borrow().clone().expect("mounted Inbox view");
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window.update(|window, cx| {
        let focus = view.read(cx).focus_handle.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("right");
    window.update(|_, cx| assert_eq!(view.read(cx).state.filter, InboxTab::NeedsYou));
    let reached_answered = (0..8).any(|_| {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Answered")
                        && item.visible()
                        && item.focused() == Some(true)
                })
        })
    });
    assert!(reached_answered, "Answered is reachable by Tab");
    let enter = gpui::Keystroke::parse("enter").expect("Enter parses");
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    window.update(|_, cx| assert_eq!(view.read(cx).state.filter, InboxTab::Answered));
    for (key, filter, label) in [
        ("left", InboxTab::NeedsYou, "Needs you"),
        ("right", InboxTab::Answered, "Answered"),
    ] {
        window.simulate_keystrokes(key);
        window.update(|window, cx| {
            assert_eq!(view.read(cx).state.filter, filter);
            window.draw(cx).clear(cx);
            assert!(
                view.read(cx)
                    .segment_group_focus
                    .contains_focused(window, cx)
            );
            assert!(
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| {
                        item.visible()
                            && item.focused() == Some(true)
                            && item.label().is_some_and(|text| text.starts_with(label))
                    }),
                "{label} receives focus after {key}"
            );
        });
    }
}

#[gpui::test]
async fn definitive_retry_rejection_removes_the_old_retry_toast(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let input = test_support::ask_routed_question(&data);
    let decision = input.answer.decision;
    let project = data.project();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            DecisionsView::new(
                &data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });
        *mounted.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("mounted Inbox view");
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window
        .condition(&view, |view, _| view.state.can_answer())
        .await;
    executor.shutdown_background();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.state.draft = "Preserve this draft".into();
            view.begin_submission(input.clone(), cx);
        })
    });
    window
        .condition(&view, |view, _| view.state.can_retry_answer())
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t send your answer."))
                && items.iter().any(|item| {
                    item.label() == Some("Retry")
                        && item.bounds().top() >= gpui::px(0.)
                        && item.bounds().bottom() <= gpui::px(900.)
                })
        },
    )
    .await;
    window.update(|_, cx| view.update(cx, |view, cx| view.reload(false, cx)));
    window
        .condition(&view, |view, _| view.failed_load.is_some())
        .await;
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    let list_retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        use crate::toast_stack::ToastWindowExt as _;
        assert!(
            !window.has_toast1::<DecisionsView>(super::super::answer::ANSWER_FAILURE_STATUS, cx),
            "answer toast has fully expired"
        );
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let retry_count = |id: &'static str| {
            snapshots
                .iter()
                .filter(|item| {
                    item.visible()
                        && item.label() == Some("Retry")
                        && item.path().contains(&gpui::ElementId::from(id))
                })
                .count()
        };
        assert_eq!(
            retry_count("retry-answer"),
            1,
            "answer Retry remains after the toast expires"
        );
        let (request, _) = view
            .read(cx)
            .failed_load
            .expect("independent Inbox read failed");
        assert!(
            !window.has_toast1::<DecisionsView>("Couldn’t load the Inbox.", cx),
            "read toast has fully expired"
        );
        let id = if view.read(cx).retained_load_failure().is_some() {
            "retry-inbox-refresh"
        } else {
            "retry-inbox-load"
        };
        assert_eq!(
            retry_count(id),
            1,
            "independent Inbox read remains recoverable"
        );
        let retry = snapshots
            .iter()
            .find(|item| {
                item.visible()
                    && item.label() == Some("Retry")
                    && item.path().contains(&gpui::ElementId::from(id))
                    && item.disabled() != Some(true)
            })
            .expect("enabled Inbox read Retry");
        assert!(view.read(cx).state.can_retry_answer());
        assert_eq!(view.read(cx).state.draft, "Preserve this draft");
        (request, retry.bounds().center())
    });
    let (previous, position) = list_retry;
    window.simulate_click(position, gpui::Modifiers::default());
    window
        .condition(&view, |view, _| {
            view.failed_load
                .is_some_and(|(request, _)| request != previous)
        })
        .await;
    window.update(|_, cx| {
        assert!(view.read(cx).state.can_retry_answer());
        assert_eq!(view.read(cx).state.draft, "Preserve this draft");
    });
    let recovered = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        recovered.handle().clone(),
        project,
        "Inbox",
    );
    let mut other = input;
    other.answer.command = hull_core::CommandId::new();
    recovered.block_on(data.answer_decision(other)).unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.data = data.host_data();
            view.retry(cx);
        })
    });
    window
        .condition(&view, |view, _| view.state.pending_answer.is_none())
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            !items
                .iter()
                .any(|item| item.label() == Some("Couldn’t send your answer."))
        },
    )
    .await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.state
                .change_filter(crate::decisions::InboxTab::Answered);
            view.reload(false, cx);
        })
    });
    window
        .condition(&view, |view, _| {
            view.state.rows.iter().any(|row| row.request.id == decision)
        })
        .await;
    window.update(|_, cx| {
        view.update(cx, |view, _| {
            assert!(view.state.select(Some(decision)));
            assert_eq!(view.state.draft, "Preserve this draft");
        })
    });
}

#[test]
fn leaving_failed_answer_unblocks_other_question_and_keeps_draft() {
    let (snapshot, input) = crate::decisions::test_support::fixture();
    let (other, _) = crate::decisions::test_support::fixture();
    let decision = snapshot.request.id;
    let other_id = other.request.id;
    let mut state = crate::decisions::InboxState::default();
    state.rows = vec![snapshot, other];
    state.selected = Some(decision);
    state.status = crate::decisions::InboxStatus::Ready;
    state.draft = "Keep this draft".into();
    assert!(state.begin_answer(input.clone()));
    assert!(state.finish_answer_with_status(input.answer.command, "Something went wrong.".into()));
    assert!(state.select(Some(other_id)));
    assert!(state.pending_answer.is_none());
    assert!(state.can_answer());
    assert!(state.select(Some(decision)));
    assert_eq!(state.draft, "Keep this draft");
}

#[test]
fn refresh_removing_failed_answer_unblocks_next_question() {
    let (snapshot, input) = crate::decisions::test_support::fixture();
    let (other, _) = crate::decisions::test_support::fixture();
    let decision = snapshot.request.id;
    let other_id = other.request.id;
    let mut state = crate::decisions::InboxState::default();
    state.rows = vec![snapshot, other.clone()];
    state.selected = Some(decision);
    state.status = crate::decisions::InboxStatus::Ready;
    state.draft = "Keep this draft".into();
    assert!(state.begin_answer(input.clone()));
    assert!(state.finish_answer_with_status(input.answer.command, "Something went wrong.".into()));
    let request = state.begin_load(crate::decisions::InboxTab::NeedsYou);
    assert!(state.finish_load(
        request,
        Ok(hull_core::DecisionInboxPage {
            decisions: vec![other],
            next_after_id: None,
        }),
        false,
        false
    ));
    assert_eq!(state.selected, Some(other_id));
    assert!(state.pending_answer.is_none());
    assert!(state.can_answer());
}

#[test]
fn answered_direct_detail_clears_failed_pending_answer() {
    let (mut snapshot, input) = crate::decisions::test_support::fixture();
    let decision = snapshot.request.id;
    let mut state = crate::decisions::InboxState::default();
    state.status = crate::decisions::InboxStatus::Ready;
    assert!(state.begin_direct_detail(decision));
    assert!(state.finish_direct_detail(decision, Some(snapshot.clone())));
    state.draft = "Keep this draft".into();
    assert!(state.begin_answer(input.clone()));
    assert!(state.finish_answer_with_status(input.answer.command, "Something went wrong.".into()));
    snapshot.request.state = DecisionState::Answered;
    assert!(state.finish_direct_detail(decision, Some(snapshot)));
    assert!(state.pending_answer.is_none());
    assert_eq!(state.draft, "Keep this draft");
    assert!(!state.can_retry_answer());
}

#[test]
fn unknown_answer_keeps_the_same_retry_after_transient_failure() {
    let (mut snapshot, input) = crate::decisions::test_support::fixture();
    let decision = snapshot.request.id;
    let mut state = crate::decisions::InboxState::default();
    state.rows = vec![snapshot.clone()];
    state.selected = Some(decision);
    state.status = crate::decisions::InboxStatus::Ready;

    assert!(state.begin_answer(input.clone()));
    assert!(state.finish_answer_with_status(input.answer.command, "Something went wrong.".into()));
    assert!(state.can_retry_answer());

    state.status = crate::decisions::InboxStatus::Disconnected;
    assert!(state.can_retry_answer());
    state.status = crate::decisions::InboxStatus::Failed;
    assert!(state.can_retry_answer());

    snapshot.request.state = DecisionState::Answered;
    state.rows[0] = snapshot;
    assert!(state.selected_has_pending_answer());
    assert!(!state.can_retry_answer());
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Follows the real editor, failed transport, late commit, and exact-command UI retry in one scenario."
)]
async fn inline_unknown_answer_keeps_draft_and_retries_the_same_committed_command(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::default());
        cx.bind_keys([gpui::KeyBinding::new(
            "escape",
            crate::decisions_view::CloseInboxDetail,
            Some("Inbox && detail_open == true && !Input"),
        )]);
    });
    let (_scratch, runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let project = data.project();
    let input = test_support::ask_routed_question(&data);
    let decision = input.answer.decision;
    let snapshot = executor
        .block_on(data.load_decision_snapshot(vec![project], project, decision))
        .unwrap()
        .unwrap()
        .snapshot;
    let seat = snapshot.request.origin.requester;
    let Some(hull_core::DecisionSource::ToolCall {
        run,
        assistant_message,
        call,
        ..
    }) = snapshot.source
    else {
        panic!("expected the real question tool source");
    };
    let inline_data = data.clone();
    let view_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let view_for_window = view_slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            DecisionsView::new_inline(
                inline_data.host_data(),
                (Some(project), seat, run, assistant_message, call),
                decision,
                window,
                cx,
            )
        });
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Inbox view");
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window
        .condition(&view, |view, _| view.state.can_answer())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    let mut moved = Vec::new();
    for key in ["ctrl-escape", "alt-escape", "cmd-escape", "shift-escape"] {
        window.update(|window, cx| {
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx)
        });
        window.simulate_keystrokes(key);
        if !window.update(|window, cx| {
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        }) {
            moved.push(key);
        }
    }
    window.update(|window, cx| {
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx)
    });
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("escape").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    if !window.update(|window, cx| {
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
    }) {
        moved.push("held escape");
    }
    assert!(moved.is_empty(), "unexpected focus movement: {moved:?}");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("escape").unwrap(),
    });
    window.simulate_input("x");
    assert_eq!(
        window.update(|_, cx| view.read(cx).editor.read(cx).value()),
        "x"
    );
    window.simulate_keystrokes("tab");
    window.update(|_, cx| {
        assert!(view.read(cx).editor.read(cx).value().starts_with('x'));
        assert!(view.read(cx).state.can_answer());
    });
    window.update(|window, cx| {
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx)
    });
    window.simulate_keystrokes("escape");
    assert!(window.update(|window, cx| { view.read(cx).choice_focus_handle.is_focused(window) }));
    window.update(|window, cx| {
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("Keep this exact draft");
    executor.shutdown_background();
    window.simulate_keystrokes("secondary-enter");
    window
        .condition(&view, |view, _| view.state.can_retry_answer())
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Retry")
                    && item.bounds().top() >= gpui::px(0.)
                    && item.bounds().bottom() <= gpui::px(900.)
            })
        },
    )
    .await;
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        assert_eq!(window.toasts(cx).len(), 1);
    });
    let pending = window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.state.draft, "Keep this exact draft");
        assert_eq!(
            view.state.answer_status.as_deref(),
            Some("Couldn’t send your answer.")
        );
        assert!(!view.state.can_answer());
        view.state.pending_answer.clone().unwrap()
    });
    window.update(|window, cx| {
        let focus = view.read(cx).focus_handle.clone();
        focus.focus(window, cx);
    });
    window.simulate_keystrokes("secondary-enter");
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx)
                .state
                .pending_answer
                .as_ref()
                .unwrap()
                .answer
                .command,
            pending.answer.command
        );
    });
    let recovered = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        recovered.handle().clone(),
        project,
        "Inline answers",
    );
    recovered
        .block_on(runtime.answer_decision(pending.clone()))
        .unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.data = data.host_data();
            assert_eq!(
                view.state.pending_answer.as_ref().unwrap().answer.command,
                pending.answer.command
            );
            view.focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("r");
    window
        .condition(&view, |view, _| {
            view.state.pending_answer.is_none()
                && view
                    .state
                    .selected()
                    .is_some_and(|snapshot| snapshot.request.state == DecisionState::Answered)
        })
        .await;
    let history = recovered
        .block_on(data.load_decision_history(vec![project], project, decision, None))
        .unwrap();
    assert_eq!(
        history
            .items
            .iter()
            .filter(|item| item.kind == DecisionActivityKind::Answered)
            .count(),
        1
    );
    let context = hull_runtime::DecisionReadContext::for_local_user(vec![project]).unwrap();
    let answer = recovered
        .block_on(runtime.get_decision(&context, project, decision))
        .unwrap()
        .expect("answered decision remains authorized")
        .answer
        .expect("Runtime returns the committed answer");
    assert_eq!(answer.command, pending.answer.command);
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(!view.state.can_answer());
        assert!(!view.state.can_retry_answer());
        assert!(view.state.answer_confirmation.is_some());
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The test covers cross-seat rejection and external answers while preserving the draft."
)]
async fn answer_elsewhere_makes_inline_question_read_only_without_losing_the_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_scratch, _runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let project = data.project();
    let input = test_support::ask_routed_question(&data);
    let decision = input.answer.decision;
    let snapshot = executor
        .block_on(data.load_decision_snapshot(vec![project], project, decision))
        .unwrap()
        .unwrap()
        .snapshot;
    let seat = snapshot.request.origin.requester;
    let Some(hull_core::DecisionSource::ToolCall {
        run,
        assistant_message,
        call,
        ..
    }) = snapshot.source
    else {
        panic!("expected the real question tool source");
    };
    let wrong_data = data.clone();
    let (wrong_view, wrong_window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new_inline(
            wrong_data.host_data(),
            (Some(project), SeatId::new(), run, assistant_message, call),
            decision,
            window,
            cx,
        )
    });
    wrong_window
        .condition(&wrong_view, |view, _| view.notices.error.is_some())
        .await;
    wrong_window.update(|_, cx| assert!(!wrong_view.read(cx).state.can_answer()));
    let wrong_run_data = data.clone();
    let (wrong_run_view, wrong_run_window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new_inline(
            wrong_run_data.host_data(),
            (
                Some(project),
                seat,
                hull_core::RunId::new(),
                assistant_message,
                call,
            ),
            decision,
            window,
            cx,
        )
    });
    wrong_run_window
        .condition(&wrong_run_view, |view, _| view.notices.error.is_some())
        .await;
    wrong_run_window.update(|_, cx| assert!(!wrong_run_view.read(cx).state.can_answer()));
    let inline_data = data.clone();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new_inline(
            inline_data.host_data(),
            (Some(project), seat, run, assistant_message, call),
            decision,
            window,
            cx,
        )
    });
    window
        .condition(&view, |view, _| view.state.can_answer())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(view._clock.is_none());
        assert!(view.load_task.is_none());
        assert!(view.state.rows.is_empty());
        view.editor.read(cx).focus_handle(cx).focus(window, cx);
    });
    window.simulate_input("My unsent custom answer");
    executor.block_on(data.answer_decision(input)).unwrap();
    window.update(|_, cx| view.update(cx, |view, cx| view.refresh_inline_answer(cx)));
    window
        .condition(&view, |view, _| {
            view.state
                .selected()
                .is_some_and(|snapshot| snapshot.request.state == DecisionState::Answered)
        })
        .await;
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(!view.state.can_answer());
        assert_eq!(view.state.draft, "My unsent custom answer");
        assert_eq!(
            view.editor.read(cx).value().as_str(),
            "My unsent custom answer"
        );
        let focus = view.focus_handle.clone();
        focus.focus(window, cx);
    });
    window.simulate_keystrokes("secondary-enter");
    window.update(|_, cx| assert!(view.read(cx).state.pending_answer.is_none()));
    let history = executor
        .block_on(data.load_decision_history(vec![project], project, decision, None))
        .unwrap();
    assert_eq!(
        history
            .items
            .iter()
            .filter(|item| item.kind == DecisionActivityKind::Answered)
            .count(),
        1
    );
}
