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
