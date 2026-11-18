use super::*;

#[gpui::test]
async fn approval_confirmation_requires_plain_enter(test_cx: &mut gpui::TestAppContext) {
    approval_confirmation(test_cx, "enter").await;
}

#[gpui::test]
async fn approval_confirmation_requires_plain_space(test_cx: &mut gpui::TestAppContext) {
    approval_confirmation(test_cx, "space").await;
}

#[expect(
    clippy::too_many_lines,
    reason = "Exercises the rendered approval flow from focused-row Enter through cancellation and confirmation."
)]
async fn approval_confirmation(test_cx: &mut gpui::TestAppContext, activation: &str) {
    use crate::runtime_data::RuntimeProjectData;
    use hull_core::{CommandId, DecisionQuestionKind, ProjectId};
    use hull_runtime::{Runtime, Store};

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

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("inbox-approval.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    // The approval is intentionally absent from Store, so the original request
    // will be rejected. Keep that worker parked until the transient confirmation
    // and pending-submission state has been asserted below.
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.create_project(
            CommandId::new(),
            project,
            "Inbox approval test".into(),
            root.path().to_owned(),
        ))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Inbox approval test",
    );
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            snapshot.request.scope = hull_core::DecisionScope::Project(
                hull_core::Scope::new(project, None, None).expect("project scope"),
            );
            let (mut other, _) = crate::decisions::test_support::fixture();
            other.request.scope = snapshot.request.scope;
            other.request.question = "Another pending question".into();
            snapshot.request.question_kind = DecisionQuestionKind::ApproveAction;
            snapshot.request.response_options[0].response = DecisionResponseKind::Approve;
            snapshot.request.response_options[0].label = "Approve".into();
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot, other];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.state.inbox_count = crate::decisions::InboxCountState::Ready(1);
            assert!(view.state.select(Some(decision)));
            view.detail_open = true;
            for _ in 0..6 {
                let answered = DecisionId::new();
                view.submitted_decisions.insert(answered, Some(project));
                view.refresh_answer_continuation(Some(project), answered, cx);
            }
            view.row_focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.simulate_next_frame(cx);
    });
    assert!(window.update(|window, cx| { view.read(cx).row_focus_handle.is_focused(window) }));

    window.simulate_keystrokes("enter");
    let awaiting_confirmation = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.confirmation.is_some(),
            view.state.answer_in_flight,
            view.state.pending_answer.is_none(),
        )
    });
    assert_eq!(
        awaiting_confirmation,
        (true, false, true),
        "plain Enter on the focused Approve row must not submit"
    );
    window.update(|window, cx| {
        let destination = cx.focus_handle();
        let original = view.update(cx, |view, cx| {
            let original = view.state.selected.unwrap();
            let other = view.state.rows[1].request.id;
            view.open_decision(Some(project), other, window, cx);
            original
        });
        destination.focus(window, cx);
        window.simulate_next_frame(cx);
        assert!(
            destination.is_focused(window),
            "closed confirmation must not take focus"
        );
        view.update(cx, |view, cx| {
            view.open_decision(Some(project), original, window, cx);
            view.row_focus_handle.focus(window, cx);
        });
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    });
    window.run_until_parked();
    assert!(
        window.update(|window, cx| { view.read(cx).confirmation_cancel_focus.is_focused(window) })
    );
    window.simulate_keystrokes("ctrl-enter");
    assert!(
        window.update(|window, cx| {
            let view = view.read(cx);
            view.confirmation.is_some()
                && view.confirmation_cancel_focus.is_focused(window)
                && !view.state.answer_in_flight
                && view.state.pending_answer.is_none()
        }),
        "modified activation must not cancel the confirmation"
    );
    let (confirmation_to_test, unrelated_decision) = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.confirmation
                .clone()
                .expect("approval requires confirmation"),
            view.state.rows[1].request.id,
        )
    });

    let escape = gpui::Keystroke::parse("escape").expect("Escape parses");
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: escape.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    let cancel_escape = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.confirmation.is_none(),
            view.state.answer_in_flight,
            view.state.pending_answer.is_none(),
            view.detail_open,
        )
    });
    assert_eq!(cancel_escape, (true, false, true, true));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    });
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: escape.clone(),
        is_held: true,
        prefer_character_input: false,
    });
    assert!(window.update(|_, cx| view.read(cx).detail_open));
    assert!(window.update(|_, cx| view.read(cx).escape_key_down));
    window.update(|window, cx| window.blur(cx));
    assert!(!window.update(|_, cx| view.read(cx).escape_key_down));
    window.simulate_event(gpui::KeyUpEvent { keystroke: escape });
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.row_focus_handle.focus(window, cx));
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    });

    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    });
    window.run_until_parked();
    window.simulate_keystrokes("tab");
    assert!(
        window.update(|window, cx| { view.read(cx).confirmation_confirm_focus.is_focused(window) })
    );
    window.simulate_keystrokes("shift-tab");
    assert!(window.update(|window, cx| view.read(cx).confirmation_cancel_focus.is_focused(window)));
    window.simulate_keystrokes("tab");
    assert!(
        window.update(|window, cx| view.read(cx).confirmation_confirm_focus.is_focused(window))
    );
    for keys in [
        "ctrl-enter",
        "alt-enter",
        "cmd-enter",
        "shift-enter",
        "ctrl-space",
        "alt-space",
        "cmd-space",
        "shift-space",
    ] {
        window.simulate_keystrokes(keys);
        let modified = window.update(|window, cx| {
            let view = view.read(cx);
            (
                view.confirmation.is_some(),
                view.state.answer_in_flight,
                view.state
                    .pending_answer
                    .as_ref()
                    .map(|input| input.answer.payload.clone()),
                view.confirmation_confirm_focus.is_focused(window),
            )
        });
        assert_eq!(
            modified,
            (true, false, None, true),
            "{keys} must not approve the action"
        );
    }
    window.simulate_keystrokes(activation);
    let submitted = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.confirmation.is_none(),
            view.state.answer_in_flight,
            view.state
                .pending_answer
                .as_ref()
                .is_some_and(|input| input.answer.payload == DecisionResponsePayload::Approve),
            view.state.answer_status.clone(),
        )
    });
    assert_eq!(
        submitted,
        (true, true, true, Some("Saving your answer…".into())),
        "explicit confirmation starts exactly the pending approval"
    );

    // Keep the current-thread Tokio runtime parked until the pending state is asserted.
    let (stop_driver, driver_stopped) = tokio::sync::oneshot::channel::<()>();
    let driver = std::thread::spawn(move || {
        executor.block_on(async { drop(driver_stopped.await) });
        executor
    });
    window
        .condition(&view, |view, _| !view.state.answer_in_flight)
        .await;
    drop(stop_driver);
    let _executor = driver.join().expect("Tokio driver finishes");
    window.update(|_, cx| {
        let state = &view.read(cx).state;
        assert!(state.pending_answer.is_none());
        assert!(!state.answer_in_flight);
        assert!(state.answer_status.as_deref().is_some_and(|status| {
            status.starts_with("Answer rejected: The question is no longer available.")
        }));
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.state.answer_in_flight = false;
            view.state.pending_answer = None;
            view.confirmation = Some(confirmation_to_test.clone());
            view.confirmation_focus = ConfirmationFocusState::Active;
            view.confirmation_cancel_focus.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.refresh_external(&[unrelated_decision], window, cx);
        });
        window.draw(cx).clear(cx);
    });
    assert!(window.update(|_, cx| view.read(cx).confirmation.is_some()));
    assert!(
        window.update(|window, cx| { view.read(cx).confirmation_cancel_focus.is_focused(window) })
    );

    let selected_decision = confirmation_to_test.answer.decision;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.refresh_external(&[selected_decision], window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        view.read(cx)
            .confirmation_confirm_focus
            .clone()
            .focus(window, cx)
    });
    window.simulate_keystrokes(activation);
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            view.confirmation.is_some(),
            "confirmation awaits authoritative comparison"
        );
        assert!(
            !view.state.can_answer(),
            "approval is disabled while reconciling"
        );
        assert!(
            !view.state.answer_in_flight,
            "stale activation must not submit"
        );
        assert_eq!(
            view.state.answer_status.as_deref(),
            Some(
                "This question changed elsewhere. Checking its current status. Your draft is kept."
            )
        );
    });
    window.update(|window, cx| {
        let destination = cx.focus_handle();
        view.update(cx, |view, cx| view.focus(window, cx));
        destination.focus(window, cx);
        window.simulate_next_frame(cx);
        assert!(
            destination.is_focused(window),
            "deferred Inbox focus must respect navigation"
        );
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises compact row navigation, opening, and focus restoration together."
)]
async fn compact_row_enter_opens_detail_without_answering(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::default());
        cx.bind_keys([gpui::KeyBinding::new(
            "escape",
            crate::decisions_view::CloseInboxDetail,
            Some("Inbox && detail_open == true && !Input"),
        )]);
    });
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("test data directory");
    let mut host = crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
        .expect("test host");
    let data = crate::runtime_data::test_support::create_host_project(&host);
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(700.)));
    window.run_until_parked();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (snapshot, _) = crate::decisions::test_support::fixture();
            let (mut second, _) = crate::decisions::test_support::fixture();
            second.request.scope = snapshot.request.scope;
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot, second];
            view.state.status = crate::decisions::InboxStatus::Ready;
            assert!(view.state.select(Some(decision)));
            view.row_focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    let first = window.update(|_, cx| view.read(cx).state.selected);
    window.simulate_keystrokes("down");
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(!view.detail_open);
        assert_ne!(view.state.selected, first);
        assert!(view.row_focus_handle.is_focused(window));
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(view.detail_open);
        assert!(view.confirmation.is_none());
        assert!(!view.state.answer_in_flight);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("‹ Questions"))
        );
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        let (detail_open, editor_focused, focus_handle) = {
            let view = view.read(cx);
            (
                view.detail_open,
                view.editor.read(cx).focus_handle(cx).is_focused(window),
                view.focus_handle.clone(),
            )
        };
        assert!(
            detail_open,
            "the editor keeps its plain Escape pass-through"
        );
        assert!(editor_focused);
        focus_handle.focus(window, cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(!view.detail_open);
        assert!(view.row_focus_handle.is_focused(window));
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises the answer-choice keyboard, draft, and submission-source behavior in one flow."
)]
fn answer_choice_requires_explicit_selection_and_preserves_custom_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::RuntimeProjectData;
    use hull_core::{
        CommandId, DecisionConstraint, DecisionResponsePayload, DecisionValue, ProjectId,
    };
    use hull_runtime::{DecisionInboxFilter, Runtime, Store};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("inbox-choice.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.create_project(
            CommandId::new(),
            project,
            "Inbox choice test".into(),
            root.path().to_owned(),
        ))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Inbox choice test",
    );
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });

    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    let (decision, option) = window.update(|window, cx| {
        let decision = view.update(cx, |view, _cx| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            let mut second = snapshot.request.response_options[0].clone();
            second.id = hull_core::DecisionOptionId::new();
            second.label = "Other".to_owned();
            snapshot.request.response_options.push(second);
            snapshot.request.scope = hull_core::DecisionScope::Project(
                hull_core::Scope::new(project, None, None).expect("project scope"),
            );
            let decision = snapshot.request.id;
            let option = snapshot.request.response_options[0].id;
            view.state.rows = vec![snapshot];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.state.inbox_count = crate::decisions::InboxCountState::Ready(1);
            assert!(view.state.select(Some(decision)));
            view.detail_open = false;
            let request = &view.state.selected().expect("selected question").request;
            assert!(!footer_can_answer(
                request,
                "",
                view.selected_answer_choice().is_some(),
            ));
            (decision, option)
        });
        window.draw(cx).clear(cx);
        window.blur(cx);
        window.focus_next(cx);
        decision
    });
    for _ in 0..8 {
        if window.update(|window, cx| view.read(cx).choice_focus_handle.is_focused(window)) {
            break;
        }
        window.simulate_keystrokes("tab");
    }
    assert!(window.update(|window, cx| view.read(cx).choice_focus_handle.is_focused(window)));
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(700.)));
    assert!(window.update(|window, cx| view.read(cx).row_focus_handle.is_focused(window)));
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        assert!(view.read(cx).detail_open);
        assert!(!view.read(cx).state.answer_in_flight);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("‹ Questions"))
        );
    });
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.detail_open = false;
            view.choice_focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });

    window.simulate_keystrokes("cmd-enter");
    let unselected = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.state.answer_status.clone(),
            view.state.pending_answer.is_none(),
            view.state.answer_in_flight,
            view.choice_selection,
        )
    });
    assert_eq!(
        unselected,
        (Some("Choose an answer".to_owned()), true, false, None)
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let button = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| snapshot.label() == Some("Answer"))
            .expect("Answer button");
        assert_eq!(button.disabled(), Some(true));
    });
    window.simulate_keystrokes("down");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.state.selected, Some(decision));
        assert_eq!(view.choice_focus, Some((decision, 1)));
    });
    window.simulate_keystrokes("1");
    assert_eq!(
        window.update(|_, cx| view.read(cx).choice_selection),
        Some((decision, 0))
    );
    window.simulate_keystrokes("down space");
    assert_eq!(
        window.update(|_, cx| view.read(cx).choice_selection),
        Some((decision, 1))
    );
    window.simulate_keystrokes("up space");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.choice_selection, Some((decision, 0)));
        let request = &view.state.selected().expect("selected question").request;
        assert!(footer_can_answer(
            request,
            &view.state.draft,
            view.selected_answer_choice().is_some(),
        ));
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.state.rows[0].request.response_options.truncate(1);
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.simulate_keystrokes("x");
    let initial_edit = window.update(|_, cx| {
        let view = view.read(cx);
        (view.state.draft.clone(), view.state.answer_status.clone())
    });
    assert_eq!(initial_edit, ("x".into(), None));

    let draft = "Unsent custom draft".to_owned();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value(draft.clone(), window, cx);
            });
            view.state.draft.clone_from(&draft);
            view.select_answer_choice(decision, 0, window, cx);
            assert_eq!(view.state.draft, draft);
            assert_eq!(view.editor.read(cx).value(), draft);
            assert_eq!(view.choice_selection, Some((decision, 0)));
            view.state.rows[0].request.response_options[0].constraints = vec![
                DecisionConstraint::AllowedValues(vec![DecisionValue::Text("Keep".into())]),
            ];
            let request = &view.state.selected().expect("selected question").request;
            assert!(manual_answer_payload(request, "invalid retained draft").is_none());
            assert!(footer_can_answer(
                request,
                "invalid retained draft",
                view.selected_answer_choice().is_some(),
            ));
            view.state.rows[0].request.response_options[0]
                .constraints
                .clear();
        });
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.simulate_keystrokes("y");
    let edited = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.state.draft.clone(),
            view.selected_answer_choice(),
            view.choice_selection,
        )
    });
    assert_ne!(edited.0, draft);
    assert!(edited.0.contains('y'));
    assert!(edited.1.is_none());
    assert!(edited.2.is_none());

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let (_, custom_payload) = manual_answer_payload(
                &view.state.selected().expect("selected question").request,
                &view.state.draft,
            )
            .expect("edited draft is a valid custom answer");
            assert_eq!(
                custom_payload,
                DecisionResponsePayload::Choose {
                    value: DecisionValue::Text(view.state.draft.clone()),
                }
            );

            view.select_answer_choice(decision, 0, window, cx);
            assert_eq!(view.state.draft, edited.0);
            view.answer_footer(window, cx);
            let pending = view
                .state
                .pending_answer
                .as_ref()
                .expect("selected preset is submitted");
            assert_eq!(pending.answer.selected_option, option);
            assert_eq!(
                pending.answer.payload,
                DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("Keep".into()),
                }
            );
        });
    });
}
