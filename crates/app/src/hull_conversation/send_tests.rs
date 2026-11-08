use super::*;
use hull_runtime::{Runtime, Store};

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

struct ConversationHost {
    view: Entity<HullConversationView>,
}

impl Render for ConversationHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}

#[gpui::test]
fn pressing_return_to_send_does_not_require_a_tokio_timer_runtime(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        view.update(cx, |view, _| {
            drop(view.load_task.take());
            view.history_load = HistoryLoad::Ready;
        });
        ConversationHost { view }
    });

    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.editor
                .update(cx, |editor, cx| editor.set_value("hi", window, cx));
            view.focus_composer(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();

    assert!(window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        view.sending && view.turns.len() == 1 && view.turns[0].user_text == "hi"
    }));
}

#[gpui::test]
fn composer_keeps_draft_editable_and_stops_an_admitted_stream(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let command = CommandId::new();
    let cancellation = tokio_util::sync::CancellationToken::new();
    let (host, window) = test_cx.add_window_view::<_, ConversationHost>(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        view.update(cx, |view, cx| {
            drop(view.load_task.take());
            view.history_load = HistoryLoad::Ready;
            view.stream_generation = 1;
            view.streaming_command = Some(command);
            view.sending = true;
            view.cancellation = Some(cancellation.clone());
            view.turns.push(HostConversationTurn {
                command_id: command,
                user_text: "hello".to_owned(),
                assistant_text: None,
                state: HostConversationTurnState::Pending,
                failure: None,
            });
            view.list.splice(0..0, 1);
            view.apply_submission(
                Ok(HostConversationSubmission {
                    turn: HostConversationTurn {
                        command_id: command,
                        user_text: "hello".to_owned(),
                        assistant_text: None,
                        state: HostConversationTurnState::Pending,
                        failure: None,
                    },
                    admitted_new: true,
                }),
                command,
                1,
                cx,
            );
        });
        ConversationHost { view }
    });

    assert!(window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        !view.sending && view.streaming_command == Some(command) && view.cancellation.is_some()
    }));
    window.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(800.)));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_keystrokes("draft");
    assert!(window.update(|_, cx| {
        host.read(cx).view.read(cx).editor.read(cx).value().as_str() == "draft"
    }));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let stop_button = window
        .debug_bounds("hull-chat.send")
        .expect("active response keeps its Stop button");
    window.simulate_click(stop_button.center(), gpui::Modifiers::default());

    assert!(cancellation.is_cancelled());
    assert!(window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        !view.sending
            && view.send_task.is_none()
            && view.stop_requested_for == Some(command)
            && view.streaming_command == Some(command)
            && view.editor.read(cx).value().as_str() == "draft"
    }));
}

#[gpui::test]
fn edit_retry_prefills_only_proven_unsent_turn_without_overwriting_or_sending(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let command = CommandId::new();
    let button_id: &'static str = Box::leak(format!("hull-edit-retry-{command}").into_boxed_str());
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        view.update(cx, |view, _| {
            drop(view.load_task.take());
            view.history_load = HistoryLoad::Ready;
            view.turns.push(HostConversationTurn {
                command_id: command,
                user_text: "original message".into(),
                assistant_text: None,
                state: HostConversationTurnState::Failed,
                failure: Some("Provider request failed".into()),
            });
            view.list.splice(0..0, 1);
        });
        ConversationHost { view }
    });

    window.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(800.)));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.debug_bounds(button_id).is_none());

    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, _| {
            view.turns[0].failure = Some(UNADMITTED_TURN_FAILURE.to_owned());
            view.refresh_turn_row(command);
        });
        window.draw(cx).clear(cx);
    });
    let button_bounds = window
        .debug_bounds(button_id)
        .expect("proven-unsent failed turn offers edit and retry");

    // The rendered button is stale by the time it is clicked. The handler must
    // recheck the authoritative failure marker instead of trusting the render.
    window.update(|_, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, _| {
            view.turns[0].failure = Some("Provider request failed".to_owned());
        });
    });
    window.simulate_click(button_bounds.center(), gpui::Modifiers::default());
    assert!(window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        view.editor.read(cx).value().is_empty() && !view.sending
    }));

    // Restore eligibility without redrawing, then prove raw nonempty drafts are
    // preserved before allowing an explicit edit action.
    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.turns[0].failure = Some(UNADMITTED_TURN_FAILURE.to_owned());
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("  ", window, editor_cx);
            });
        });
    });
    window.simulate_click(button_bounds.center(), gpui::Modifiers::default());
    assert!(window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        view.editor.read(cx).value().as_str() == "  " && !view.sending
    }));

    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value(String::new(), window, editor_cx);
            });
        });
    });
    window.simulate_click(button_bounds.center(), gpui::Modifiers::default());
    assert!(window.update(|window, cx| {
        let view = host.read(cx).view.read(cx);
        view.editor.read(cx).value().as_str() == "original message"
            && view.editor.read(cx).focus_handle(cx).is_focused(window)
            && !view.sending
    }));
}
