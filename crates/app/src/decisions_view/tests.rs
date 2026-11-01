use super::*;








#[test]
fn active_inbox_voice_capture_blocks_answer_and_escape_but_not_dictate() {
    assert!(voice_capture_blocks_key(
        "enter",
        Some(InboxKeyAction::AnswerSelected),
        true
    ));
    assert!(voice_capture_blocks_key("escape", None, true));
    assert!(!voice_capture_blocks_key(
        "cmd-shift-d",
        Some(InboxKeyAction::Dictate),
        true
    ));
    assert!(!voice_capture_blocks_key(
        "enter",
        Some(InboxKeyAction::AnswerSelected),
        false
    ));
}

fn routing_context() -> InboxKeyRoutingContext {
    InboxKeyRoutingContext {
        named_action: None,
        focus: InboxFocusStop::Other,
        input_state: InboxKeyInputState::Plain,
        detail_open: false,
        answer_action: InboxActionAvailability::Unavailable,
        proposal_action: InboxActionAvailability::Unavailable,
        retry_action: InboxActionAvailability::Unavailable,
        choice_key: InboxChoiceKey::None,
    }
}

#[test]
fn named_reject_and_retry_bindings_dispatch_defaults_and_custom_chords() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let mut keymap = crate::keymap::KeymapState::with_path(directory.path().join("keymap.json"));
    assert_eq!(
        crate::keymap::display_state_chord(crate::keymap::ActionId::RejectInbox, &keymap)
            .as_deref(),
        Some("X")
    );
    assert_eq!(
        crate::keymap::display_state_chord(crate::keymap::ActionId::RetryInbox, &keymap).as_deref(),
        Some("R")
    );

    for (chord, expected) in [
        ("x", InboxKeyAction::RejectSelected),
        ("r", InboxKeyAction::Retry),
    ] {
        let event = gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse(chord).expect("default shortcut parses"),
            is_held: false,
            prefer_character_input: false,
        };
        assert_eq!(
            named_inbox_key_action(&event, Some(&keymap)),
            Some(expected)
        );
    }

    keymap
        .set(crate::keymap::ActionId::RejectInbox, Some("q".to_owned()))
        .expect("customize Reject");
    keymap
        .set(crate::keymap::ActionId::RetryInbox, Some("t".to_owned()))
        .expect("customize Retry");
    assert_eq!(
        crate::keymap::display_state_chord(crate::keymap::ActionId::RejectInbox, &keymap)
            .as_deref(),
        Some("Q")
    );
    assert_eq!(
        crate::keymap::display_state_chord(crate::keymap::ActionId::RetryInbox, &keymap).as_deref(),
        Some("T")
    );

    for (chord, expected) in [
        ("q", InboxKeyAction::RejectSelected),
        ("t", InboxKeyAction::Retry),
    ] {
        let event = gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse(chord).expect("custom shortcut parses"),
            is_held: false,
            prefer_character_input: false,
        };
        assert_eq!(
            named_inbox_key_action(&event, Some(&keymap)),
            Some(expected)
        );
    }
    for chord in ["x", "r"] {
        let event = gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse(chord).expect("default shortcut parses"),
            is_held: false,
            prefer_character_input: false,
        };
        assert_eq!(named_inbox_key_action(&event, Some(&keymap)), None);
        assert_eq!(
            inbox_key_action(chord, InboxKeyContext::default()),
            InboxKeyAction::Unhandled
        );
    }
}



#[test]
fn local_choice_keys_precede_conflicting_named_actions() {
    let focused_enter = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::AcceptSelected),
        focus: InboxFocusStop::Choices,
        detail_open: true,
        answer_action: InboxActionAvailability::Available,
        choice_key: InboxChoiceKey::Local,
        ..routing_context()
    });
    assert_eq!(focused_enter, InboxKeyRoute::LocalChoice);

    let choice_digit = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::RejectSelected),
        focus: InboxFocusStop::Choices,
        detail_open: true,
        proposal_action: InboxActionAvailability::Available,
        choice_key: InboxChoiceKey::Digit,
        ..routing_context()
    });
    assert_eq!(choice_digit, InboxKeyRoute::LocalChoice);

    let row_digit = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::Retry),
        focus: InboxFocusStop::Row,
        detail_open: true,
        retry_action: InboxActionAvailability::Available,
        choice_key: InboxChoiceKey::Digit,
        ..routing_context()
    });
    assert_eq!(row_digit, InboxKeyRoute::LocalChoice);

    let row_down = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::RejectSelected),
        focus: InboxFocusStop::Row,
        detail_open: true,
        choice_key: InboxChoiceKey::RowNext,
        ..routing_context()
    });
    assert_eq!(
        row_down,
        InboxKeyRoute::Action(InboxKeyAction::MoveSelection(1))
    );

    let row_up = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::Retry),
        focus: InboxFocusStop::Row,
        detail_open: true,
        choice_key: InboxChoiceKey::RowPrevious,
        ..routing_context()
    });
    assert_eq!(
        row_up,
        InboxKeyRoute::Action(InboxKeyAction::MoveSelection(-1))
    );
}





#[test]
fn manual_answer_payload_uses_editor_draft_without_changing_choice_labels() {
    let (snapshot, _) = crate::decisions::tests::fixture();
    let draft = "1";
    let option_id = snapshot.request.response_options[0].id;
    let visible_choice = detail::answer_choices(&snapshot.request, "");
    assert_eq!(visible_choice[0].2, "Keep");
    assert_eq!(
        visible_choice[0].1,
        DecisionResponsePayload::Choose {
            value: DecisionValue::Text("Keep".into())
        }
    );
    assert_eq!(
        manual_answer_payload(&snapshot.request, draft),
        Some((
            option_id,
            DecisionResponsePayload::Choose {
                value: DecisionValue::Text("1".into())
            }
        ))
    );
}

#[test]
fn valid_manual_draft_enables_footer_for_multi_choice_without_proposal() {
    let (mut snapshot, _) = crate::decisions::tests::fixture();
    let mut second = snapshot.request.response_options[0].clone();
    second.id = DecisionOptionId::new();
    second.label = "Use another value".into();
    snapshot.request.response_options.push(second);

    assert!(footer_can_answer(
        &snapshot.request,
        "My answer",
        false,
        false
    ));
    assert!(!footer_can_answer(&snapshot.request, "", false, false));
    assert!(footer_can_answer(&snapshot.request, "", true, false));
    assert!(footer_can_answer(&snapshot.request, "", false, true));

    snapshot.request.response_options[0].response = DecisionResponseKind::ResolveBlock;
    snapshot.request.response_options.truncate(1);
    assert!(!footer_can_answer(&snapshot.request, "  \n", false, false));
    assert!(footer_can_answer(
        &snapshot.request,
        "Resolved",
        false,
        false
    ));
}

#[test]
fn confirmation_keys_cancel_and_confirm_once_but_ignore_held_enter() {
    assert_eq!(
        confirmation_key_action("escape", false, false, ConfirmationButtonFocus::None),
        ConfirmationKeyAction::Cancel
    );
    assert_eq!(
        confirmation_key_action("enter", false, false, ConfirmationButtonFocus::Approve),
        ConfirmationKeyAction::Confirm
    );
    assert_eq!(
        confirmation_key_action("enter", false, false, ConfirmationButtonFocus::Cancel),
        ConfirmationKeyAction::Cancel
    );
    assert_eq!(
        confirmation_key_action("space", false, false, ConfirmationButtonFocus::Cancel),
        ConfirmationKeyAction::Cancel
    );
    assert_eq!(
        confirmation_key_action("space", false, false, ConfirmationButtonFocus::Approve),
        ConfirmationKeyAction::Confirm
    );
    assert_eq!(
        confirmation_key_action("enter", true, false, ConfirmationButtonFocus::Approve),
        ConfirmationKeyAction::Swallow
    );
    assert_eq!(
        confirmation_key_action("j", false, false, ConfirmationButtonFocus::None),
        ConfirmationKeyAction::Swallow
    );
    assert_eq!(
        confirmation_key_action("tab", false, false, ConfirmationButtonFocus::None),
        ConfirmationKeyAction::FocusNext
    );
    assert_eq!(
        confirmation_key_action("tab", false, true, ConfirmationButtonFocus::None),
        ConfirmationKeyAction::FocusPrevious
    );
}

#[test]
fn unconstrained_choice_submits_its_label_and_manual_draft_remains_distinct() {
    let option = hull_core::DecisionOption {
        id: DecisionOptionId::new(),
        response: DecisionResponseKind::Choose,
        label: "Wait for more evidence".into(),
        action: None,
        constraints: vec![],
    };

    assert_eq!(
        option_payloads(&option, ""),
        vec![DecisionResponsePayload::Choose {
            value: DecisionValue::Text("Wait for more evidence".into())
        }]
    );
    assert_eq!(
        option_payloads(&option, "typed answer"),
        vec![DecisionResponsePayload::Choose {
            value: DecisionValue::Text("typed answer".into())
        }]
    );
}





#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises the rendered Snooze Undo focus, timeout pause, and keyboard activation path."
)]
fn snooze_undo_stays_alive_and_activates_from_keyboard_focus(test_cx: &mut gpui::TestAppContext) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::{Runtime, RuntimeCommand, Store};
    use std::time::{Duration, Instant};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.bind_keys(super::inbox_editor_tab_bindings()));

    let root = tempfile::tempdir().expect("test data directory");
    let mut keymap = crate::keymap::KeymapState::with_path(root.path().join("keymap.json"));
    keymap
        .set(crate::keymap::ActionId::AnswerInbox, None)
        .expect("unbind the default answer chord for this routing regression");
    keymap
        .set(
            crate::keymap::ActionId::NextInbox,
            Some("cmd-enter".to_owned()),
        )
        .expect("bind a custom command chord for the routing regression");
    test_cx.update(|cx| cx.set_global(keymap));
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("inbox-snooze-undo.sqlite")).expect("test store"),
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
            name: "Inbox Snooze Undo test".into(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Inbox Snooze Undo test",
    );
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            false,
            window,
            cx,
        )
    });

    window.simulate_resize(gpui::size(px(1440.), px(900.)));

    let snoozed_id = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (mut snoozed, _) = crate::decisions::tests::fixture();
            snoozed.request.scope =
                hull_core::Scope::new(project, None, None).expect("project scope");
            let snoozed_id = snoozed.request.id;
            let (mut selected, _) = crate::decisions::tests::fixture();
            selected.request.scope = snoozed.request.scope;
            selected.request.question = "Selected after snooze".into();
            let selected_id = selected.request.id;
            let mut alternate = selected.request.response_options[0].clone();
            alternate.id = hull_core::DecisionOptionId::new();
            alternate.label = "Alternate answer".into();
            selected.request.response_options.push(alternate);
            let (mut following, _) = crate::decisions::tests::fixture();
            following.request.scope = snoozed.request.scope;
            following.request.question = "Next after custom shortcut".into();
            let following_id = following.request.id;
            view.state.rows = vec![snoozed, selected, following];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.state.inbox_count = crate::decisions::InboxCountState::Ready(3);
            assert!(view.state.select(Some(snoozed_id)));
            assert!(!view.detail_open, "wide entry keeps narrow detail closed");
            view.row_focus_handle.focus(window, cx);
            view.snooze_selected(window, cx);
            assert!(view.state.snoozed.contains(&snoozed_id));
            assert_eq!(
                view.state.selected().map(|snapshot| snapshot.request.id),
                Some(selected_id)
            );
            assert!(view.row_focus_handle.is_focused(window));
            (snoozed_id, following_id)
        })
    });
    let (snoozed_id, following_id) = snoozed_id;
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(!view.detail_open, "preserve the actual wide entry state");
        assert!(
            view.notices.toast.is_some(),
            "Undo toast must be present before traversal"
        );
        assert!(
            view.row_focus_handle.is_focused(window),
            "Snooze must leave focus on the replacement selected row"
        );
    });
    let mut visited =
        vec![window.update(|window, cx| window.focused(cx).expect("selected row is focused"))];
    let mut saw_choices = false;
    let mut saw_dictate = false;
    let mut saw_editor = false;
    let mut reached_undo = false;
    for tab_step in 0..24 {
        window.simulate_keystrokes("tab");
        let (focused, is_undo, focus_target, focused_handle, undo_handle) =
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
                let view = view.read(cx);
                assert!(!view.detail_open, "Tab changed narrow navigation state");
                assert!(
                    view.notices.toast.is_some(),
                    "Undo expired during traversal"
                );
                let choices_focused = view.choice_focus_handle.is_focused(window);
                let dictate_focused = view.voice_focus_handle.is_focused(window);
                let editor_focused = view.editor.read(cx).focus_handle(cx).is_focused(window);
                let row_focused = view.row_focus_handle.is_focused(window);
                let is_undo = view.snooze_undo_focus_handle.contains_focused(window, cx);
                saw_choices |= choices_focused;
                saw_dictate |= dictate_focused;
                saw_editor |= editor_focused;
                let focus_target = if is_undo {
                    "Undo"
                } else if editor_focused {
                    "editor"
                } else if choices_focused {
                    "choices"
                } else if row_focused {
                    "row"
                } else {
                    "other control"
                };
                let focused = window.focused(cx).expect("Tab retains native focus");
                (
                    focused.clone(),
                    is_undo,
                    focus_target,
                    format!("{focused:?}"),
                    format!("{:?}", view.snooze_undo_focus_handle),
                )
            });
        assert!(
            !visited.contains(&focused),
            "Tab cycled before reaching Undo at step {tab_step}; focused {focus_target} ({focused_handle}), Undo focus matched: {is_undo} ({undo_handle})"
        );
        window.simulate_keystrokes("shift-tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert_eq!(
                window.focused(cx).as_ref(),
                visited.last(),
                "reverse traversal must be the exact inverse"
            );
        });
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(
                focused.is_focused(window),
                "forward traversal must restore the same control"
            );
        });
        visited.push(focused);
        if is_undo {
            reached_undo = true;
            break;
        }
    }
    assert!(
        saw_choices && saw_dictate && saw_editor && reached_undo,
        "native order must include choices, Dictate, editor and Undo"
    );

    // Dictate remains a native toggle button. Modified Inbox shortcuts must still
    // dispatch normally when it has focus rather than activating voice capture.
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.voice_focus_handle.focus(window, cx));
        window.draw(cx).clear(cx);
    });
    for chord in ["shift-space", "cmd-space"] {
        window.simulate_keystrokes(chord);
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.update(|window, cx| {
            let view = view.read(cx);
            assert!(
                matches!(view.inbox_voice.state, super::voice::VoiceState::Idle),
                "modified {chord} must not activate Dictate"
            );
            assert!(view.voice_focus_handle.is_focused(window));
        });
    }
    window.simulate_keystrokes("cmd-enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.state.selected().map(|snapshot| snapshot.request.id),
            Some(following_id),
            "custom Cmd+Enter must still dispatch while Dictate is focused"
        );
        assert!(matches!(
            view.inbox_voice.state,
            super::voice::VoiceState::Idle
        ));
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.snooze_undo_focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });

    for chord in [
        "ctrl-enter",
        "alt-enter",
        "shift-enter",
        "cmd-space",
        "ctrl-space",
        "alt-space",
        "shift-space",
    ] {
        window.simulate_keystrokes(chord);
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.update(|_, cx| {
            let view = view.read(cx);
            assert!(
                view.state.snoozed.contains(&snoozed_id),
                "modified {chord} must not undo the snooze"
            );
            assert!(
                view.notices.toast.is_some(),
                "modified {chord} must not dismiss the Undo toast"
            );
        });
    }

    // Cmd+Enter is a user-configurable Inbox shortcut here. It must dispatch
    // normally while Undo has focus instead of being consumed as activation.
    window.simulate_keystrokes("cmd-enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.state.selected().map(|snapshot| snapshot.request.id),
            Some(following_id),
            "the modified shortcut must still dispatch while Undo is focused"
        );
        assert!(view.state.snoozed.contains(&snoozed_id));
        assert!(view.notices.toast.is_some());
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(view.editor.read(cx).focus_handle(cx).is_focused(window));
        assert!(!view.snooze_undo_focus_handle.is_focused(window));
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.snooze_undo_focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(view.snooze_undo_focus_handle.is_focused(window));
        assert!(view.notices.toast.is_some());
    });

    window.update(|window, cx| {
        view.update(cx, |view, _cx| {
            view.notices.tick(Instant::now() + Duration::from_secs(10));
            assert!(view.notices.toast.is_some());
            assert!(view.state.snoozed.contains(&snoozed_id));
        });
        window.draw(cx).clear(cx);
    });

    window.simulate_keystrokes("enter enter");
    let undone = window.update(|_, cx| {
        let view = view.read(cx);
        (
            !view.state.snoozed.contains(&snoozed_id),
            view.snoozed_toast.is_none(),
            view.notices.toast.is_none(),
        )
    });
    assert_eq!(undone, (true, true, true));

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.state
                .rows
                .retain(|snapshot| snapshot.request.id == snoozed_id);
            assert!(view.state.select(Some(snoozed_id)));
            view.detail_open = true;
            view.row_focus_handle.focus(window, cx);
            view.snooze_selected(window, cx);
            assert!(view.state.selected().is_none());
            assert!(view.snooze_undo_focus_handle.is_focused(window));
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("enter");
    let last_row_undone = window.update(|_, cx| {
        let view = view.read(cx);
        (
            !view.state.snoozed.contains(&snoozed_id),
            view.state.selected().map(|snapshot| snapshot.request.id),
            view.notices.toast.is_none(),
        )
    });
    assert_eq!(last_row_undone, (true, Some(snoozed_id), true));
}

#[test]
fn rejected_nested_answer_binding_keeps_next_dispatch_intact() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let mut keymap = crate::keymap::KeymapState::with_path(directory.path().join("keymap.json"));
    assert_eq!(
        keymap.set(crate::keymap::ActionId::AnswerInbox, Some("j".to_owned())),
        Err("Next".to_owned())
    );
    let event = gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("j").expect("j parses"),
        is_held: false,
        prefer_character_input: false,
    };

    assert_eq!(
        named_inbox_key_action(&event, Some(&keymap)),
        Some(InboxKeyAction::MoveSelection(1))
    );
    assert!(crate::keymap::matches_state(
        &event,
        crate::keymap::ActionId::NextInbox,
        &keymap
    ));
}




















#[test]
fn reply_keeps_unicode_draft_and_defer_never_invents_a_timestamp() {
    let mut option = hull_core::DecisionOption {
        id: DecisionOptionId::new(),
        response: DecisionResponseKind::ResolveBlock,
        label: "Send".into(),
        constraints: vec![],
        action: None,
    };
    assert_eq!(
        option_payloads(&option, "  回答  "),
        vec![DecisionResponsePayload::ResolveBlock {
            answer: "  回答  ".into()
        }]
    );
    option.response = DecisionResponseKind::Reject;
    assert_eq!(
        option_payloads(&option, "  "),
        vec![DecisionResponsePayload::Reject { reason: None }]
    );
    option.response = DecisionResponseKind::Defer;
    assert_eq!(
        option_payloads(&option, "tomorrow"),
        vec![DecisionResponsePayload::Defer { until: None }]
    );
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises retained Inbox content through a real Runtime outage and mounted refresh."
)]
fn keyboard_header_refresh_keeps_loaded_inbox_rows_after_runtime_failure(
    cx: &mut gpui::TestAppContext,
) {
    use crate::shell::runtime_data::{RuntimeProjectData, test_support};
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode, Store};

    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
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
            root: Some(root.path().to_owned()),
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
                false,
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
            view.state.status,
            view.state
                .rows
                .iter()
                .any(|row| row.request.id == decision_id),
            view.state.selected,
        )
    });
    assert_eq!(initial.0, crate::decisions::InboxStatus::Ready);
    assert!(
        initial.1,
        "the real Runtime decision should load into Inbox"
    );
    assert_eq!(initial.2, Some(decision_id));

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
            view.state.status,
            view.state
                .rows
                .iter()
                .any(|row| row.request.id == decision_id),
            view.state.selected,
            view.list_load_message(),
        )
    });
    assert_eq!(failed.0, crate::decisions::InboxStatus::Failed);
    assert!(failed.1, "a failed refresh must retain the last loaded row");
    assert_eq!(failed.2, Some(decision_id));
    assert_eq!(
        failed.3,
        Some("Could not refresh Inbox. Showing your last loaded items.")
    );
    window.update(|window, cx| window.draw(cx).clear(cx));
}




