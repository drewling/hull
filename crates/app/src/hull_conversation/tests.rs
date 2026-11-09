use super::*;
use hull_runtime::{Runtime, ShutdownMode, Store};
use std::time::{Duration, Instant};

fn test_controller() -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    HullConversationController,
) {
    let root = tempfile::tempdir().expect("isolated chat data directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test Runtime executor starts");
    let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![])
        .expect("test Runtime starts");
    let controller = HullConversationController::new(runtime, executor.handle().clone());
    (root, executor, controller)
}

#[gpui::test]
fn draft_typed_during_startup_load_survives_runtime_restart(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().expect("isolated chat data directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test Runtime executor starts");
    let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![])
        .expect("test Runtime starts");
    let controller = HullConversationController::new(runtime.clone(), executor.handle().clone());
    let startup_controller = controller.clone();
    let (host, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| HullConversationView::new(startup_controller, window, cx));
        ConversationHost { view }
    });
    let expected_draft = "Draft typed while conversation history loads";

    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let composer_focused = window.update(|window, cx| {
        let view = host.read(cx).view.read(cx);
        view.editor.read(cx).focus_handle(cx).is_focused(window)
    });
    assert!(composer_focused, "composer should receive simulated input");
    window.simulate_input(expected_draft);

    let input_state = window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        (
            matches!(view.history_load, HistoryLoad::Loading),
            view.editor.read(cx).value().to_string(),
        )
    });
    assert_eq!(input_state, (true, expected_draft.to_owned()));

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let _ = executor.block_on(controller.load_draft());
        window.run_until_parked();
        if window.update(|_, cx| host.read(cx).view.read(cx).history_load != HistoryLoad::Loading) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "conversation startup load did not finish"
        );
    }

    let composer_value = window.update(|_, cx| {
        host.read(cx)
            .view
            .read(cx)
            .editor
            .read(cx)
            .value()
            .to_string()
    });
    assert_eq!(composer_value, expected_draft);

    let save_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        window.run_until_parked();
        let saved = executor
            .block_on(controller.load_draft())
            .expect("draft can be read before Runtime restart");
        if saved.text == expected_draft {
            break;
        }
        assert!(
            Instant::now() < save_deadline,
            "startup draft edit was not persisted"
        );
    }

    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("first Runtime shuts down cleanly");
    let reopened_runtime = Runtime::new(
        Store::open(root.path().join("hull.sqlite"))
            .expect("Store reopens from same data directory"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("Runtime reopens from same data directory");
    let reopened_controller =
        HullConversationController::new(reopened_runtime.clone(), executor.handle().clone());
    let reopened_draft = executor
        .block_on(reopened_controller.load_draft())
        .expect("draft loads after Runtime restart");
    assert_eq!(reopened_draft.text, expected_draft);
    executor
        .block_on(reopened_runtime.shutdown(ShutdownMode::Drain))
        .expect("reopened Runtime shuts down cleanly");
}

fn pending_turn(command_id: CommandId) -> HostConversationTurn {
    HostConversationTurn {
        command_id,
        user_text: "hello".into(),
        assistant_text: None,
        state: HostConversationTurnState::Pending,
        failure: None,
    }
}

struct ConversationHost {
    view: Entity<HullConversationView>,
}

impl Render for ConversationHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}

#[gpui::test]
fn stop_stays_pending_until_runtime_send_completion(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let command = CommandId::new();
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        ConversationHost { view }
    });
    let cancellation = CancellationToken::new();

    window.update(|window, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            drop(view.load_task.take());
            view.history_load = HistoryLoad::Ready;
            view.stream_generation = 1;
            view.streaming_command = Some(command);
            view.sending = true;
            view.cancellation = Some(cancellation.clone());
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("keep this draft", window, editor_cx);
            });
            view.submitted_draft = Some("keep this draft".to_owned());

            view.turns.push(pending_turn(command));
            view.list.splice(0..0, 1);
            view.stop(cx);
            view.stop(cx);
        });
    });
    assert!(cancellation.is_cancelled());
    assert!(window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        view.sending && view.stop_requested_for == Some(command)
    }));
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.debug_bounds("hull-chat-stopping").is_some());

    window.update(|_, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            let mut turn = pending_turn(command);
            turn.state = HostConversationTurnState::Uncertain;
            view.apply_submission(
                Ok(HostConversationSubmission {
                    turn,
                    admitted_new: true,
                }),
                command,
                1,
                cx,
            );
        });
    });
    assert!(window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        !view.sending
            && view.stop_requested_for.is_none()
            && view.stop_failure_for.is_none()
            && view.turns[0].state == HostConversationTurnState::Uncertain
            && view.editor.read(cx).value() == "keep this draft"
    }));
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.debug_bounds("hull-chat-stopping").is_none());
    assert!(window.debug_bounds("hull-unconfirmed-status").is_some());
}

#[gpui::test]
fn send_while_reply_runs_keeps_draft_and_shows_notice(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let command = CommandId::new();
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        ConversationHost { view }
    });

    window.update(|window, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            drop(view.load_task.take());
            view.history_load = HistoryLoad::Ready;
            view.stream_generation = 1;
            view.streaming_command = Some(command);
            view.turns.push(pending_turn(command));
            view.list.splice(0..0, 1);
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("second message", window, editor_cx);
            });

            view.submit(cx);

            assert!(!view.sending);
            assert!(view.send_task.is_none());
            assert_eq!(view.turns.len(), 1);
            assert_eq!(view.editor.read(cx).value(), "second message");
            assert_eq!(view.submission_notice.as_deref(), Some(BLOCKED_SEND_NOTICE));
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.debug_bounds("hull-chat-submission-notice").is_some());
}

#[gpui::test]
fn failed_stop_shows_status_recovery_without_resending(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let command = CommandId::new();
    let retry_id: &'static str =
        Box::leak(format!("hull-refresh-status-{command}").into_boxed_str());
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        ConversationHost { view }
    });
    let cancellation = CancellationToken::new();

    window.update(|_, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            drop(view.load_task.take());
            view.history_load = HistoryLoad::Ready;
            view.stream_generation = 1;
            view.streaming_command = Some(command);
            view.sending = true;
            view.cancellation = Some(cancellation);
            view.turns.push(pending_turn(command));
            view.list.splice(0..0, 1);
            view.stop(cx);
            view.apply_submission(
                Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                command,
                1,
                cx,
            );
        });
    });

    assert!(window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        !view.sending
            && view.stop_requested_for.is_none()
            && view.stop_failure_for == Some(command)
            && view.local_errors.contains_key(&command)
            && view.local_errors.get(&command)
                == Some(&hull_runtime::RuntimeError::StoreWorkerFailed.to_string())
            && view.stream_reconciling == Some(command)
    }));
    window.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(800.)));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.debug_bounds("hull-chat-stop-failure").is_some());
    assert!(window.debug_bounds(retry_id).is_some());

    window.update(|_, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            view.accept_settled_turn(
                command,
                HostConversationTurn {
                    command_id: command,
                    user_text: "failed message".to_owned(),
                    assistant_text: None,
                    state: HostConversationTurnState::Uncertain,
                    failure: None,
                },
                cx,
            );
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.debug_bounds("hull-runtime-error").is_some());
    assert!(window.debug_bounds("hull-unconfirmed-status").is_none());
}

#[gpui::test]
fn late_send_error_keeps_completed_turn_effects(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        ConversationHost { view }
    });

    let first = CommandId::new();
    window.update(|window, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            view.history_load = HistoryLoad::Ready;
            view.stream_generation = 1;
            view.sending = true;
            view.active = false;
            view.submitted_draft = Some("first message".to_owned());
            view.editor.update(cx, |editor, cx| {
                editor.set_value("", window, cx);
            });

            view.turns.push(HostConversationTurn {
                command_id: first,
                user_text: "first message".into(),
                assistant_text: Some("completed reply".into()),
                state: HostConversationTurnState::Completed,
                failure: None,
            });
            view.apply_submission(
                Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                first,
                1,
                cx,
            );
        });
    });
    window.run_until_parked();
    let first_state = window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        (
            view.editor.read(cx).value().to_string(),
            view.unread,
            view.local_errors.contains_key(&first),
        )
    });
    assert_eq!(first_state, (String::new(), true, false));
}

#[gpui::test]
fn late_stream_completion_after_send_error_preserves_newer_draft_and_sets_unread(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let command = CommandId::new();
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        ConversationHost { view }
    });

    window.update(|window, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            view.history_load = HistoryLoad::Ready;
            view.streaming_command = Some(command);
            view.stream_generation = 1;
            view.sending = true;
            view.active = false;
            view.unread = false;
            view.submitted_draft = Some("submitted draft".to_owned());
            view.editor.update(cx, |editor, cx| {
                editor.set_value("newer draft", window, cx);
            });

            view.turns.push(HostConversationTurn {
                command_id: command,
                user_text: "submitted draft".to_owned(),
                assistant_text: None,
                state: HostConversationTurnState::Pending,
                failure: None,
            });
            view.list.splice(0..0, 1);

            view.apply_submission(
                Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                command,
                1,
                cx,
            );
            let disposition = view.apply_stream_event(
                command,
                1,
                HostConversationStreamEvent {
                    command_id: command,
                    sequence: 1,
                    update: hull_runtime::HostConversationStreamUpdate::TurnSettled(
                        HostConversationTurn {
                            command_id: command,
                            user_text: "submitted draft".to_owned(),
                            assistant_text: Some("completed reply".to_owned()),
                            state: HostConversationTurnState::Completed,
                            failure: None,
                        },
                    ),
                },
                cx,
            );
            assert!(matches!(disposition, StreamDisposition::Settled));
        });
    });
    window.run_until_parked();

    let settled = window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        (
            view.editor.read(cx).value().to_string(),
            view.unread,
            view.local_errors.contains_key(&command),
            view.streaming_command,
        )
    });
    assert_eq!(settled, ("newer draft".to_owned(), true, false, None));
}

#[gpui::test]
fn stream_sequence_gaps_reconcile_and_stale_deltas_are_ignored(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let command = CommandId::new();
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        ConversationHost { view }
    });

    window.update(|_, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            view.history_load = HistoryLoad::Ready;
            view.streaming_command = Some(command);
            view.stream_generation = 2;
            view.stream_sequence = 1;
            view.streaming_text = "first".to_owned();
            view.turns.push(pending_turn(command));
            view.list.splice(0..0, 1);
            let text_delta = |sequence: u64, text: &str| HostConversationStreamEvent {
                command_id: command,
                sequence,
                update: hull_runtime::HostConversationStreamUpdate::TextDelta(text.to_owned()),
            };

            let stale = view.apply_stream_event(command, 1, text_delta(2, "stale"), cx);
            assert!(matches!(stale, StreamDisposition::Continue));

            let duplicate = view.apply_stream_event(command, 2, text_delta(1, "duplicate"), cx);
            assert!(matches!(duplicate, StreamDisposition::Continue));
            assert_eq!(view.stream_sequence, 1);
            assert_eq!(view.streaming_text, "first");

            let gap = view.apply_stream_event(command, 2, text_delta(3, "gap"), cx);
            assert!(matches!(gap, StreamDisposition::Reconcile));
            assert_eq!(view.stream_reconciling, Some(command));
            assert!(view.streaming_text.is_empty());

            let after_gap = view.apply_stream_event(command, 2, text_delta(4, "after gap"), cx);
            assert!(matches!(after_gap, StreamDisposition::Continue));
            assert_eq!(view.stream_sequence, 1);
            assert!(view.streaming_text.is_empty());
        });
    });
}

#[gpui::test]
fn missing_send_row_does_not_unlock_without_durable_recovery(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let command = CommandId::new();
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        ConversationHost { view }
    });

    window.update(|window, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            view.history_load = HistoryLoad::Ready;
            view.streaming_command = Some(command);
            view.stream_generation = 1;
            view.sending = true;
            view.submitted_draft = Some("original draft".to_owned());
            view.stream_reconciling = Some(command);
            view.editor.update(cx, |editor, cx| {
                editor.set_value("original draft", window, cx);
            });

            view.turns.push(HostConversationTurn {
                command_id: command,
                user_text: "original draft".into(),
                assistant_text: None,
                state: HostConversationTurnState::Pending,
                failure: None,
            });
            view.list.splice(0..0, 1);
            view.apply_submission(
                Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                command,
                1,
                cx,
            );

            assert!(matches!(
                view.apply_history_action(command, 1, HistoryAction::ShowUnavailable, cx),
                ReconcileResult::Unavailable
            ));
            assert_eq!(view.streaming_command, Some(command));
            assert_eq!(view.turns.len(), 1);

            assert!(matches!(
                view.apply_history_action(command, 1, HistoryAction::Missing, cx),
                ReconcileResult::Unavailable
            ));
            assert_eq!(view.streaming_command, Some(command));
            assert_eq!(view.turns.len(), 1);
            assert_eq!(view.editor.read(cx).value().as_str(), "original draft");
            assert_eq!(view.submission_notice, None);
        });
    });
}

#[gpui::test]
fn rejected_send_keeps_original_visible_when_draft_was_edited(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();

    for current_draft in ["newer draft", "another draft"] {
        let command = CommandId::new();
        let current_draft = current_draft.to_owned();
        let (host, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| HullConversationView::new(controller.clone(), window, cx));
            ConversationHost { view }
        });

        window.update(|window, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                view.history_load = HistoryLoad::Ready;
                view.streaming_command = Some(command);
                view.stream_generation = 1;
                view.sending = true;
                view.submitted_draft = Some("original message".to_owned());
                view.stream_reconciling = Some(command);
                view.editor.update(cx, |editor, cx| {
                    editor.set_value(current_draft.clone(), window, cx);
                });

                view.turns.push(HostConversationTurn {
                    command_id: command,
                    user_text: "original message".to_owned(),
                    assistant_text: None,
                    state: HostConversationTurnState::Pending,
                    failure: None,
                });
                view.list.splice(0..0, 1);
                view.apply_submission(
                    Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                    command,
                    1,
                    cx,
                );

                let recovered_turn = HostConversationTurn {
                    command_id: command,
                    user_text: "original message".to_owned(),
                    assistant_text: None,
                    state: HostConversationTurnState::Failed,
                    failure: Some(UNADMITTED_TURN_FAILURE.to_owned()),
                };
                assert!(matches!(
                    view.apply_unadmitted_recovery(
                        command,
                        1,
                        HostConversationTurnRecovery::InsertedFailed(recovered_turn),
                        "original message",
                        cx,
                    ),
                    ReconcileResult::Settled
                ));
                assert_eq!(view.streaming_command, None);
                assert_eq!(view.turns.len(), 1);
                assert_eq!(view.turns[0].user_text, "original message");
                assert_eq!(view.turns[0].state, HostConversationTurnState::Failed);
                assert_eq!(
                    view.turns[0].failure.as_deref(),
                    Some(UNADMITTED_TURN_FAILURE)
                );
                assert_eq!(view.editor.read(cx).value().as_str(), current_draft);
                assert_eq!(
                    view.submission_notice.as_deref(),
                    Some(CHANGED_DRAFT_NOTICE)
                );
            });
        });
    }
}

#[gpui::test]
fn send_clears_composer_and_rejected_send_restores_it(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        ConversationHost { view }
    });

    let command = window.update(|window, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            drop(view.load_task.take());
            view.history_load = HistoryLoad::Ready;
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("hello there", window, editor_cx);
            });
            view.submit(cx);
            view.streaming_command
        })
    });
    window.run_until_parked();
    let command = command.expect("send started");
    window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        assert_eq!(view.editor.read(cx).value().as_str(), "");
        assert_eq!(view.turns[0].user_text, "hello there");
    });

    window.update(|_, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            let generation = view.stream_generation;
            view.apply_submission(
                Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                command,
                generation,
                cx,
            );
            let failed = HostConversationTurn {
                command_id: command,
                user_text: "hello there".to_owned(),
                assistant_text: None,
                state: HostConversationTurnState::Failed,
                failure: Some(UNADMITTED_TURN_FAILURE.to_owned()),
            };
            view.apply_unadmitted_recovery(
                command,
                generation,
                HostConversationTurnRecovery::InsertedFailed(failed),
                "hello there",
                cx,
            );
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        assert_eq!(view.editor.read(cx).value().as_str(), "hello there");
        assert_eq!(view.turns[0].user_text, "hello there");
    });
}

#[gpui::test]
fn durable_unadmitted_turn_preserves_matching_draft(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let command = CommandId::new();
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        ConversationHost { view }
    });

    window.update(|window, cx| {
        let entity = host.read(cx).view.clone();
        entity.update(cx, |view, cx| {
            view.history_load = HistoryLoad::Ready;
            view.streaming_command = Some(command);
            view.stream_generation = 1;
            view.sending = true;
            view.submitted_draft = Some("original message".to_owned());
            view.stream_reconciling = Some(command);
            view.editor.update(cx, |editor, cx| {
                editor.set_value("original message", window, cx);
            });

            view.turns.push(HostConversationTurn {
                command_id: command,
                user_text: "original message".to_owned(),
                assistant_text: None,
                state: HostConversationTurnState::Pending,
                failure: None,
            });
            view.list.splice(0..0, 1);
            view.apply_submission(
                Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                command,
                1,
                cx,
            );

            assert!(matches!(
                view.apply_unadmitted_recovery(
                    command,
                    1,
                    HostConversationTurnRecovery::InsertedFailed(HostConversationTurn {
                        command_id: command,
                        user_text: "original message".to_owned(),
                        assistant_text: None,
                        state: HostConversationTurnState::Failed,
                        failure: Some(UNADMITTED_TURN_FAILURE.to_owned()),
                    }),
                    "original message",
                    cx,
                ),
                ReconcileResult::Settled
            ));
        });
    });
    window.run_until_parked();

    let recovered = window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        (
            view.editor.read(cx).value().to_string(),
            view.submission_notice.clone(),
            view.turns[0].state,
        )
    });
    assert_eq!(
        recovered,
        (
            "original message".to_owned(),
            Some(UNADMITTED_SEND_NOTICE.to_owned()),
            HostConversationTurnState::Failed,
        )
    );
}
