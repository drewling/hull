use super::*;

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
#[allow(
    clippy::too_many_lines,
    reason = "Exercises the answer-choice keyboard, draft, and submission-source behavior in one flow."
)]
fn answer_choice_requires_explicit_selection_and_preserves_custom_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::{
        CommandId, DecisionConstraint, DecisionResponsePayload, DecisionValue, ProjectId,
    };
    use hull_runtime::{DecisionInboxFilter, Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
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
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });

    let (decision, option) = window.update(|window, cx| {
        let decision = view.update(cx, |view, cx| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::tests::fixture();
            snapshot.request.response_options.truncate(1);
            snapshot.request.scope =
                hull_core::Scope::new(project, None, None).expect("project scope");
            let decision = snapshot.request.id;
            let option = snapshot.request.response_options[0].id;
            view.state.rows = vec![snapshot];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.state.inbox_count = crate::decisions::InboxCountState::Ready(1);
            assert!(view.state.select(Some(decision)));
            view.detail_open = true;
            let request = &view.state.selected().expect("selected question").request;
            assert!(!footer_can_answer(
                request,
                "",
                view.selected_answer_choice().is_some(),
            ));
            view.choice_focus_handle.focus(window, cx);
            (decision, option)
        });
        window.draw(cx).clear(cx);
        decision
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
        view.update(cx, |view, cx| {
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
            view.answer_footer(cx);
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
