use super::*;

struct InboxTabFocusHarness {
    stops: Vec<(&'static str, FocusHandle)>,
}

impl Render for InboxTabFocusHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().children(
            self.stops
                .iter()
                .enumerate()
                .map(|(index, (label, focus))| {
                    div()
                        .id(("inbox-tab-focus-stop", index))
                        .track_focus(focus)
                        .tab_stop(true)
                        .child(*label)
                }),
        )
    }
}

#[test]
fn inbox_shortcut_mapping_preserves_native_tab_handling() {
    assert_eq!(
        inbox_key_action(
            "escape",
            InboxKeyContext {
                detail_open: true,
                ..Default::default()
            }
        ),
        InboxKeyAction::CloseDetail
    );
    assert_eq!(
        inbox_key_action(
            "enter",
            InboxKeyContext {
                proposal_action: InboxActionAvailability::Available,
                ..Default::default()
            }
        ),
        InboxKeyAction::AcceptSelected
    );
    for (can_answer, transition_pending, transition_in_flight) in [
        (true, true, false),
        (false, false, false),
        (true, false, true),
    ] {
        assert_eq!(
            inbox_key_action(
                "enter",
                InboxKeyContext {
                    proposal_action: if proposal_action_is_available(
                        can_answer,
                        transition_pending,
                        transition_in_flight,
                    ) {
                        InboxActionAvailability::Available
                    } else {
                        InboxActionAvailability::Unavailable
                    },
                    ..Default::default()
                }
            ),
            InboxKeyAction::Unhandled,
            "proposal shortcuts must be unavailable while an answer or transition is pending"
        );
    }
    assert_eq!(
        inbox_key_action("x", InboxKeyContext::default()),
        InboxKeyAction::Unhandled
    );
    assert_eq!(
        inbox_key_action("r", InboxKeyContext::default()),
        InboxKeyAction::Unhandled
    );
    assert_eq!(
        inbox_key_action(
            "tab",
            InboxKeyContext {
                proposal_action: InboxActionAvailability::Available,
                ..Default::default()
            }
        ),
        InboxKeyAction::Unhandled,
        "Tab must use the native control order rather than the inbox shortcut handler"
    );

    let (first, _) = crate::decisions::tests::fixture();
    let (mut selected, _) = crate::decisions::tests::fixture();
    selected.request.question = "Selected question".into();
    selected.request.scope = first.request.scope;
    let selected_id = selected.request.id;
    let mut state = InboxState::default();
    state.rows = vec![first, selected];
    assert!(state.select(state.rows.first().map(|row| row.request.id)));
    assert_eq!(state.move_selection(1), Some(selected_id));
    assert_eq!(
        state.selected().map(|row| row.request.id),
        Some(selected_id),
        "Enter is routed through accept_selected, which reads this selected row"
    );
    assert_eq!(
        state.selected().map(|row| row.request.question.as_str()),
        Some("Selected question")
    );
}

#[test]
fn scoped_inbox_queries_use_only_the_authorized_project() {
    let first = ProjectId::new();
    let second = ProjectId::new();
    let unauthorized = ProjectId::new();
    let authorized = [first, second];

    assert_eq!(
        inbox_query_project_ids(&authorized, Some(second)),
        vec![second]
    );
    assert_eq!(
        inbox_query_project_ids(&authorized, Some(unauthorized)),
        Vec::<ProjectId>::new()
    );
    assert_eq!(
        inbox_query_project_ids(&authorized, None),
        authorized.to_vec()
    );
}

#[gpui::test]
fn project_inbox_reentry_resets_filter_and_global_entry_preserves_it(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::CommandId;
    use hull_runtime::{DecisionInboxFilter, Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("project-inbox-entry.sqlite")).expect("test store"),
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
            name: "Project inbox entry test".into(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Project inbox entry test",
    );
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new_scoped(
            data,
            DecisionInboxFilter::InProgressElsewhere,
            Some(project),
            false,
            window,
            cx,
        )
    });

    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let (mut stale_snapshot, answer) = crate::decisions::tests::fixture();
            stale_snapshot.request.scope =
                hull_core::Scope::new(project, None, None).expect("project scope");
            let stale_decision = stale_snapshot.request.id;
            view.state.status = crate::decisions::InboxStatus::Ready;
            assert!(view.state.begin_direct_detail(stale_decision));
            assert!(
                view.state
                    .finish_direct_detail(stale_decision, Some(stale_snapshot))
            );
            assert!(view.state.begin_answer(answer.clone()));
            view.notices
                .confirm_action("A's answer recorded", std::time::Instant::now());
            view.state.change_filter(DecisionInboxFilter::Answered);
            view.set_project_scope(Some(other_project), cx);
            assert_eq!(view.state.filter, DecisionInboxFilter::WaitingOnYou);
            assert_eq!(view.state.rows.as_slice(), &[]);
            assert_eq!(view.state.direct_detail_id(), None);
            assert!(view.state.selected().is_none());
            assert!(
                view.notices.toast.is_none(),
                "scope change clears A's toast"
            );
            assert_eq!(
                view.state
                    .pending_answer
                    .as_ref()
                    .map(|pending| pending.answer.command),
                Some(answer.answer.command),
                "scope change keeps the submitted A answer for reconciliation"
            );

            view.finish_successful_answer(
                answer.answer.command,
                ManualAnswerLearningStatus::NotApplicable,
                cx,
            );
            assert!(
                view.notices.toast.is_none(),
                "late A success must not toast in B"
            );
            assert!(view.state.pending_answer.is_none());
            assert!(!view.state.answer_in_flight);
            assert!(view.state.answer_status.is_none());
            assert!(view.state.answer_confirmation.is_none());

            view.state.change_filter(DecisionInboxFilter::Answered);
            view.set_project_scope(None, cx);
            assert_eq!(view.state.filter, DecisionInboxFilter::Answered);
        });
    });
}

#[test]
fn inbox_key_routes_respect_row_choice_and_editor_focus() {
    let row_j = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::MoveSelection(1)),
        focus: InboxFocusStop::Row,
        detail_open: true,
        ..routing_context()
    });
    assert_eq!(
        row_j,
        InboxKeyRoute::Action(InboxKeyAction::MoveSelection(1))
    );

    let choice_j = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::MoveSelection(1)),
        focus: InboxFocusStop::Choices,
        detail_open: true,
        choice_key: InboxChoiceKey::Local,
        ..routing_context()
    });
    assert_eq!(choice_j, InboxKeyRoute::LocalChoice);

    let editor_digit = inbox_key_route(InboxKeyRoutingContext {
        focus: InboxFocusStop::Editor,
        detail_open: true,
        choice_key: InboxChoiceKey::Digit,
        ..routing_context()
    });
    assert_eq!(editor_digit, InboxKeyRoute::PassThrough);

    let editor_submit = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::AnswerSelected),
        focus: InboxFocusStop::Editor,
        detail_open: true,
        input_state: InboxKeyInputState::Modified,
        proposal_action: InboxActionAvailability::Available,
        ..routing_context()
    });
    assert_eq!(editor_submit, InboxKeyRoute::AnswerManual);

    let choice_submit = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::AnswerSelected),
        focus: InboxFocusStop::Choices,
        detail_open: true,
        input_state: InboxKeyInputState::Modified,
        ..routing_context()
    });
    assert_eq!(choice_submit, InboxKeyRoute::AnswerChoice);
}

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
fn named_reject_and_retry_routes_check_their_own_availability() {
    let reject = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::RejectSelected),
        proposal_action: InboxActionAvailability::Available,
        ..routing_context()
    });
    assert_eq!(
        reject,
        InboxKeyRoute::Action(InboxKeyAction::RejectSelected)
    );

    let unavailable_reject = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::RejectSelected),
        proposal_action: InboxActionAvailability::Unavailable,
        ..routing_context()
    });
    assert_eq!(unavailable_reject, InboxKeyRoute::PassThrough);

    let retry = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::Retry),
        retry_action: InboxActionAvailability::Available,
        proposal_action: InboxActionAvailability::Unavailable,
        ..routing_context()
    });
    assert_eq!(retry, InboxKeyRoute::Action(InboxKeyAction::Retry));

    let unavailable_retry = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::Retry),
        retry_action: InboxActionAvailability::Unavailable,
        ..routing_context()
    });
    assert_eq!(unavailable_retry, InboxKeyRoute::PassThrough);

    for action in [InboxKeyAction::RejectSelected, InboxKeyAction::Retry] {
        let editor_input = inbox_key_route(InboxKeyRoutingContext {
            named_action: Some(action),
            focus: InboxFocusStop::Editor,
            proposal_action: InboxActionAvailability::Available,
            retry_action: InboxActionAvailability::Available,
            ..routing_context()
        });
        assert_eq!(editor_input, InboxKeyRoute::PassThrough);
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
fn held_reject_and_retry_shortcuts_do_not_repeat() {
    for named_action in [InboxKeyAction::RejectSelected, InboxKeyAction::Retry] {
        let route = inbox_key_route(InboxKeyRoutingContext {
            named_action: Some(named_action),
            input_state: InboxKeyInputState::Held,
            proposal_action: InboxActionAvailability::Available,
            retry_action: InboxActionAvailability::Available,
            ..routing_context()
        });
        assert_eq!(route, InboxKeyRoute::PassThrough);
    }
}

#[test]
fn accept_shortcut_routes_answerable_questions_without_a_model_proposal() {
    let route = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::AcceptSelected),
        answer_action: InboxActionAvailability::Available,
        proposal_action: InboxActionAvailability::Unavailable,
        ..routing_context()
    });
    assert_eq!(route, InboxKeyRoute::Action(InboxKeyAction::AcceptSelected));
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

#[test]
fn resolve_block_requires_nonempty_editor_text_before_it_can_be_submitted() {
    let (mut snapshot, _) = crate::decisions::tests::fixture();
    let resolve_option = &mut snapshot.request.response_options[0];
    resolve_option.response = DecisionResponseKind::ResolveBlock;
    resolve_option.constraints.clear();
    assert_eq!(detail::answer_choices(&snapshot.request, ""), Vec::new());
    assert_eq!(
        detail::answer_choices(&snapshot.request, "  \n"),
        Vec::new()
    );
    assert_eq!(
        manual_answer_payload(&snapshot.request, "The issue is resolved")
            .map(|(_, payload)| payload),
        Some(DecisionResponsePayload::ResolveBlock {
            answer: "The issue is resolved".into()
        })
    );

    let option = hull_core::DecisionOption {
        id: DecisionOptionId::new(),
        response: DecisionResponseKind::ResolveBlock,
        label: "Resolve with an explanation".into(),
        action: None,
        constraints: vec![],
    };

    assert_eq!(option_payloads(&option, ""), Vec::new());
    assert_eq!(option_payloads(&option, "  \n"), Vec::new());
    assert_eq!(
        option_payloads(&option, "The issue is resolved"),
        vec![DecisionResponsePayload::ResolveBlock {
            answer: "The issue is resolved".into()
        }]
    );

    let constrained = hull_core::DecisionOption {
        constraints: vec![DecisionConstraint::NonEmptyText],
        ..option
    };
    assert_eq!(option_payloads(&constrained, ""), Vec::new());
    assert_eq!(
        option_payloads(&constrained, "safe"),
        vec![DecisionResponsePayload::ResolveBlock {
            answer: "safe".into()
        }]
    );
}

#[test]
fn approve_payload_requires_confirmation_for_every_submission_path() {
    assert!(requires_answer_confirmation(
        &DecisionResponsePayload::Approve,
        false
    ));
    assert!(!requires_answer_confirmation(
        &DecisionResponsePayload::Approve,
        true
    ));
    assert!(!requires_answer_confirmation(
        &DecisionResponsePayload::Choose {
            value: DecisionValue::Text("Keep".into())
        },
        false
    ));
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

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises the rendered choice selection and keyboard submission path."
)]
fn clicking_an_answer_choice_selects_it_without_submitting(cx: &mut gpui::TestAppContext) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::{CommandId, DecisionOptionId, ProjectId};
    use hull_runtime::{Runtime, RuntimeCommand, Store};

    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("inbox-choice-click.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    // This view-only fixture asserts synchronous submission, not Store admission.
    // Do not let a background rejection clear pending_answer before that assertion.
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Inbox choice test".into(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Inbox choice test",
    );
    let (view, window) = cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            false,
            window,
            cx,
        )
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::tests::fixture();
            snapshot.request.scope =
                hull_core::Scope::new(project, None, None).expect("project scope");
            let mut second = snapshot.request.response_options[0].clone();
            second.id = DecisionOptionId::new();
            second.label = "Wait for more evidence".into();
            snapshot.request.response_options.push(second);
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.state.inbox_count = crate::decisions::InboxCountState::Ready(1);
            assert!(view.state.select(Some(decision)));
            assert!(view.state.can_answer());
            view.detail_open = true;
            view.select_answer_choice(decision, 1, window, cx);
        });
    });

    let decision = window.update(|_, cx| {
        view.read(cx)
            .state
            .selected
            .expect("fixture decision remains selected")
    });
    let after_click = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.choice_selection,
            view.state.answer_in_flight,
            view.state.pending_answer.is_none(),
        )
    });
    assert_eq!(after_click, (Some((decision, 1)), false, true));

    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("enter");
    let submitted_choice = window.update(|_, cx| {
        let view = view.read(cx);
        view.state
            .pending_answer
            .as_ref()
            .map(|input| (input.answer.payload.clone(), input.answer.selected_option))
    });
    assert_eq!(
        submitted_choice,
        Some((
            hull_core::DecisionResponsePayload::Choose {
                value: hull_core::DecisionValue::Text("Wait for more evidence".into()),
            },
            window.update(|_, cx| {
                view.read(cx)
                    .state
                    .selected()
                    .expect("selected request")
                    .request
                    .response_options[1]
                    .id
            }),
        )),
        "Enter on a focused choice submits that choice rather than the default answer"
    );

    // Drive the original queued submission, using the same bounded dual-executor
    // pump as the Runtime-backed refresh test below. No second command is submitted.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        window.run_until_parked();
        if window.update(|_, cx| !view.read(cx).state.answer_in_flight) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "original answer did not settle"
        );
        executor.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        });
    }
    window.update(|_, cx| {
        let state = &view.read(cx).state;
        assert!(state.pending_answer.is_none());
        assert!(!state.answer_in_flight);
        assert!(state.answer_status.as_deref().is_some_and(|status| {
            status.starts_with("Answer rejected: The question is no longer available.")
        }));
    });
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises the rendered approval flow from focused-row Enter through cancellation and confirmation."
)]
fn focused_row_enter_shows_approval_confirmation_before_submission(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::{
        ArtifactRef, CommandId, ContentHash, DecisionQuestionKind, PinnedAction, ProjectId,
        ProjectRelativePath, SourceRevision,
    };
    use hull_runtime::{Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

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
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Inbox approval test".into(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Inbox approval test",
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

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::tests::fixture();
            snapshot.request.scope =
                hull_core::Scope::new(project, None, None).expect("project scope");
            let (mut other, _) = crate::decisions::tests::fixture();
            other.request.scope = snapshot.request.scope;
            other.request.question = "Another pending question".into();
            snapshot.request.question_kind = DecisionQuestionKind::ApproveAction;
            snapshot.request.response_options[0].response = DecisionResponseKind::Approve;
            snapshot.request.response_options[0].label = "Approve".into();
            let path = ProjectRelativePath::new("artifacts/change.patch")
                .expect("project-relative action path");
            let hash = ContentHash::sha256(b"approve fixture action");
            snapshot.request.response_options[0].action = Some(PinnedAction {
                artifact: ArtifactRef {
                    path: path.clone(),
                    content_hash: hash.clone(),
                    media_type: Some("text/plain".into()),
                },
                source_revision: SourceRevision::new(path, hash),
            });
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot, other];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.state.inbox_count = crate::decisions::InboxCountState::Ready(1);
            assert!(view.state.select(Some(decision)));
            view.detail_open = true;
            view.row_focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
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
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    assert!(
        window.update(|window, cx| { view.read(cx).confirmation_cancel_focus.is_focused(window) })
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

    window.simulate_keystrokes("j");
    let isolated = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.confirmation.is_some(),
            view.state.selected == view.state.rows.first().map(|row| row.request.id),
            view.state.answer_in_flight,
            view.state.pending_answer.is_none(),
        )
    });
    assert_eq!(isolated, (true, true, false, true));

    window.simulate_keystrokes("enter");
    let cancel_enter = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.confirmation.is_none(),
            view.state.answer_in_flight,
            view.state.pending_answer.is_none(),
        )
    });
    assert_eq!(cancel_enter, (true, false, true));

    window.simulate_keystrokes("enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    assert!(
        window.update(|window, cx| { view.read(cx).confirmation_cancel_focus.is_focused(window) })
    );
    window.simulate_keystrokes("space");
    let cancel_space = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.confirmation.is_none(),
            view.state.answer_in_flight,
            view.state.pending_answer.is_none(),
        )
    });
    assert_eq!(cancel_space, (true, false, true));

    window.simulate_keystrokes("enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    window.simulate_keystrokes("escape");
    assert!(window.update(|_, cx| view.read(cx).confirmation.is_none()));
    assert!(!window.update(|_, cx| view.read(cx).state.answer_in_flight));

    window.simulate_keystrokes("enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    window.simulate_keystrokes("tab");
    assert!(
        window.update(|window, cx| { view.read(cx).confirmation_confirm_focus.is_focused(window) })
    );
    window.simulate_keystrokes("enter");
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

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        window.run_until_parked();
        if window.update(|_, cx| !view.read(cx).state.answer_in_flight) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the original approval request did not settle"
        );
        executor.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        });
    }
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
    let invalidated = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.confirmation.is_none(),
            view.state.answer_status.clone(),
        )
    });
    assert_eq!(
        invalidated,
        (
            true,
            Some(
                "This question changed while you were confirming. Review it before answering."
                    .to_owned()
            ),
        )
    );
    assert!(window.update(|window, cx| view.read(cx).row_focus_handle.is_focused(window)));
}

#[gpui::test]
fn inbox_tabs_follow_the_native_tab_order_and_wrap(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);

    let stops = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let stops_for_window = stops.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let focus_stops = INBOX_FOCUS_ORDER
            .iter()
            .map(|label| (*label, cx.focus_handle().tab_stop(true)))
            .collect::<Vec<_>>();
        *stops_for_window.borrow_mut() = focus_stops.clone();
        let content = cx.new(|_| InboxTabFocusHarness { stops: focus_stops });
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    let stops = stops.borrow().clone();
    window.update(|window, cx| stops[0].1.focus(window, cx));

    crate::focus_test_support::assert_tab_cycle(window, &stops, 0);
}

struct InboxRootFocusHarness {
    focus: FocusHandle,
}

impl Render for InboxRootFocusHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus).child("Inbox detail")
    }
}

#[gpui::test]
fn narrow_inbox_keeps_root_focus_for_j_then_k_in_detail(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let focus_for_window = std::rc::Rc::new(std::cell::RefCell::new(None));
    let focus_for_setup = focus_for_window.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let focus = cx.focus_handle();
        *focus_for_setup.borrow_mut() = Some(focus.clone());
        let content = cx.new(|_| InboxRootFocusHarness { focus });
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    let focus = focus_for_window
        .borrow()
        .clone()
        .expect("Inbox root focus handle is created");
    window.update(|window, cx| {
        focus_inbox_after_selection(px(900.), &focus, window, cx);
        assert!(focus.is_focused(window));
    });

    let (first, _) = crate::decisions::tests::fixture();
    let (mut second, _) = crate::decisions::tests::fixture();
    second.request.scope = first.request.scope;
    let first_id = first.request.id;
    let second_id = second.request.id;
    let mut state = InboxState::default();
    state.rows = vec![first, second];
    state.select(Some(first_id));
    let detail_context = InboxKeyContext {
        detail_open: true,
        ..InboxKeyContext::default()
    };

    let InboxKeyAction::MoveSelection(1) = inbox_key_action("j", detail_context) else {
        panic!("J should move selection while narrow detail is open");
    };
    assert_eq!(state.move_selection(1), Some(second_id));
    let InboxKeyAction::MoveSelection(-1) = inbox_key_action("k", detail_context) else {
        panic!("K should move selection while narrow detail is open");
    };
    assert_eq!(state.move_selection(-1), Some(first_id));
}

#[test]
fn inbox_focus_targets_the_first_visible_needs_you_row() {
    let (first, _) = crate::decisions::tests::fixture();
    let (mut second, _) = crate::decisions::tests::fixture();
    second.request.scope = first.request.scope;
    let first_id = first.request.id;
    let mut state = InboxState::default();
    state.rows = vec![first, second];

    assert_eq!(first_visible_decision_id(&state), Some(first_id));
}

#[test]
fn only_block_resolution_creates_a_continuation_wake() {
    for payload in [
        DecisionResponsePayload::Choose {
            value: DecisionValue::Count(1),
        },
        DecisionResponsePayload::Approve,
        DecisionResponsePayload::Reject { reason: None },
        DecisionResponsePayload::Defer { until: None },
    ] {
        assert!(continuation_wake(&payload, false).is_none());
    }
    assert!(
        continuation_wake(
            &DecisionResponsePayload::ResolveBlock {
                answer: "Continue".into(),
            },
            false,
        )
        .is_some()
    );
}

#[test]
fn choose_controls_preserve_allowed_types_and_request_order() {
    let option = hull_core::DecisionOption {
        id: DecisionOptionId::new(),
        response: DecisionResponseKind::Choose,
        label: "Capacity".into(),
        action: None,
        constraints: vec![DecisionConstraint::AllowedValues(vec![
            DecisionValue::Count(4),
            DecisionValue::Count(2),
        ])],
    };
    assert_eq!(
        option_payloads(&option, "unrelated"),
        vec![
            DecisionResponsePayload::Choose {
                value: DecisionValue::Count(4)
            },
            DecisionResponsePayload::Choose {
                value: DecisionValue::Count(2)
            },
        ]
    );
}

#[test]
fn accept_payload_never_guesses_between_allowed_values_or_empty_block_answers() {
    let mut option = hull_core::DecisionOption {
        id: DecisionOptionId::new(),
        response: DecisionResponseKind::Choose,
        label: "Route".into(),
        action: None,
        constraints: vec![DecisionConstraint::AllowedValues(vec![
            DecisionValue::Text("left".into()),
            DecisionValue::Text("right".into()),
        ])],
    };
    assert!(default_accept_payload(&option, "").is_none());
    option.constraints = vec![DecisionConstraint::AllowedValues(vec![
        DecisionValue::Count(3),
    ])];
    assert_eq!(
        default_accept_payload(&option, ""),
        Some(DecisionResponsePayload::Choose {
            value: DecisionValue::Count(3)
        })
    );
    option.response = DecisionResponseKind::ResolveBlock;
    assert!(default_accept_payload(&option, "  ").is_none());
    assert_eq!(
        default_accept_payload(&option, "Continue"),
        Some(DecisionResponsePayload::ResolveBlock {
            answer: "Continue".into()
        })
    );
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

#[test]
fn requester_and_route_seats_use_names_instead_of_identifiers() {
    let project = ProjectId::new();
    let reviewer = SeatId::new();
    let names = HashMap::from([((project, reviewer), "Reviewer".to_owned())]);

    assert_eq!(seat_name(project, reviewer, &names), "Reviewer");
    assert_eq!(seat_name(project, SeatId::new(), &names), "Unknown seat");
}

#[test]
fn choose_option_labels_do_not_leave_a_trailing_colon_or_separator() {
    let empty = DecisionResponsePayload::Choose {
        value: DecisionValue::Text(String::new()),
    };
    let value = DecisionResponsePayload::Choose {
        value: DecisionValue::Text("Merge".into()),
    };

    assert_eq!(option_button_label("Approve", &empty), "Approve");
    assert_eq!(option_button_label("Action", &value), "Action Merge");
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Covers scoped direct navigation, answer submission, and refreshed read-only state."
)]
async fn direct_decisions_answer_only_while_waiting_and_refresh_after_answer(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::shell::runtime_data::{RuntimeProjectData, test_support};
    use hull_core::{CommandId, DecisionState, ProjectId};
    use hull_runtime::{DecisionInboxFilter, Runtime, RuntimeCommand, Store};
    use std::time::{Duration, Instant};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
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
            root: Some(root.path().to_owned()),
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
        DecisionsView::new(
            data,
            DecisionInboxFilter::InProgressElsewhere,
            false,
            window,
            cx,
        )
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
            view.open_decision(Some(project), answered_id, cx);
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
            view.open_decision(Some(project), waiting_id, cx);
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

    window.update(|_, cx| {
        view.update(cx, super::DecisionsView::answer_selected_choice);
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
