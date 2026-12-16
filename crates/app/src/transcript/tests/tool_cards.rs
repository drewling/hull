use super::*;
use hull_core::{ProjectId, SeatId};

fn mount_tool_history<'a>(
    test_cx: &'a mut gpui::TestAppContext,
    root: &std::path::Path,
    messages: Vec<Message>,
) -> (
    tokio::runtime::Runtime,
    gpui::Entity<TranscriptView>,
    &'a mut gpui::VisualTestContext,
) {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root))
        .unwrap();
    let host = crate::runtime_data::test_support::host_without_projects(
        runtime,
        executor.handle().clone(),
    );
    let target = crate::seat_view::SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let mut view = TranscriptView::new(host, target, "Hull".into(), None, window, cx);
        view.load_task = None;
        view.history_lookup_allowed = false;
        view.history_load_state = TranscriptHistoryLoadState::Loaded;
        view.initial_history = super::super::InitialHistory::Loaded;
        let run = RunId::new();
        let blocks: Vec<_> = (1..)
            .zip(messages)
            .map(|(sequence, message)| TranscriptMessageBlock {
                sequence,
                message,
                committed_at: None,
            })
            .collect();
        view.prepare_code_scroll_controls(run, &blocks, cx);
        view.edit_rows(|rows| {
            *rows = blocks
                .into_iter()
                .map(|block| TranscriptRow {
                    run,
                    kind: TranscriptRowKind::Block(block),
                })
                .collect()
        });
        view.list.reset(view.rows.len());
        view
    });
    (executor, view, window)
}

#[gpui::test]
fn tool_disclosure_accepts_keyboard_and_clicks_inside_each_edge(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let id = ToolCallId::new();
    let call = ToolCall::new(id, "project.list_projects", serde_json::json!({})).unwrap();
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(call)],
    );
    let (_executor, _, window) = mount_tool_history(cx, root.path(), vec![message]);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    let header = |window: &mut gpui::VisualTestContext, expanded: bool| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let prefix = if expanded {
                "Hide details for"
            } else {
                "Show details for"
            };
            let items = gpui_kit::base::test_support::snapshots(window);
            let button = items
                .iter()
                .find(|item| {
                    item.visible() && item.label().is_some_and(|label| label.starts_with(prefix))
                })
                .expect("visible tool disclosure in the requested state");
            (button.bounds(), button.focused())
        })
    };
    header(window, false);
    assert!((0..12).any(|_| {
        window.update(|window, cx| window.focus_next(cx));
        header(window, false).1 == Some(true)
    }));
    for expanded in [true, false] {
        window.simulate_keystrokes("enter");
        window.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        assert_eq!(header(window, expanded).1, Some(true));
    }
    let inset = gpui::px(1.);
    let (bounds, _) = header(window, false);
    for (index, point) in [
        gpui::point(bounds.left() + inset, bounds.center().y),
        gpui::point(bounds.right() - inset, bounds.center().y),
        gpui::point(bounds.center().x, bounds.top() + inset),
        gpui::point(bounds.center().x, bounds.bottom() - inset),
    ]
    .into_iter()
    .enumerate()
    {
        window.simulate_click(point, gpui::Modifiers::default());
        assert_eq!(header(window, index % 2 == 0).0, bounds);
    }
}

#[gpui::test]
fn relayed_message_disclosure_renders_and_toggles(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text:
                "Message from Reviewer on Hull:\n\nFirst line\nSecond line\nThird line\nFourth line"
                    .into(),
        }],
    )
    .with_sender_label("Reviewer".into())
    .with_display_text("First line\nSecond line\nThird line\nFourth line".into());
    let (_executor, _, window) = mount_tool_history(cx, root.path(), vec![message]);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    let disclosure = |window: &mut gpui::VisualTestContext, label: &str| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let items = gpui_kit::base::test_support::snapshots(window);
            let button = items
                .iter()
                .find(|item| item.visible() && item.label().is_some_and(|value| value == label))
                .expect("visible relayed-message disclosure");
            (button.bounds(), button.focused())
        })
    };
    disclosure(window, "Show full message from Reviewer");
    assert!((0..12).any(|_| {
        window.update(|window, cx| window.focus_next(cx));
        disclosure(window, "Show full message from Reviewer").1 == Some(true)
    }));
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    let (bounds, focused) = disclosure(window, "Hide full message from Reviewer");
    assert_eq!(focused, Some(true));
    window.simulate_click(bounds.center(), gpui::Modifiers::default());
    disclosure(window, "Show full message from Reviewer");
}

#[gpui::test]
fn stale_tool_row_does_not_pause_new_transcript(test_cx: &mut gpui::TestAppContext) {
    use crate::seat_view::SeatViewTarget;
    use gpui::{InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};
    use hull_core::{ProjectId, SeatId};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let call = ToolCall::new(ToolCallId::new(), "run_checks", serde_json::json!({})).unwrap();
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(call)],
    );
    let (executor, view, window) = mount_tool_history(test_cx, root.path(), vec![message]);
    let host = window.update(|_, cx| view.read(cx).data.clone());
    let project = ProjectId::new();
    let seat_id = SeatId::new();
    executor
        .block_on(
            host.runtime
                .create_project(project, "Next".into(), root.path().to_path_buf()),
        )
        .unwrap();
    executor
        .block_on(
            host.runtime
                .create_seat(project, seat_id, "Seat".into(), "builder".into()),
        )
        .unwrap();
    let seat = executor
        .block_on(host.runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .into_iter()
        .find(|seat| seat.seat == seat_id)
        .unwrap();
    assert_eq!(
        seat.current_run,
        Ok(None),
        "scratch seat has no current run"
    );
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let rows = view.rows.clone();
            let previous_run = rows.first().unwrap().run;
            view.set_target(host.clone(), target, "Seat".into(), Some(&seat), cx);
            view.load_task = None;
            view.history_lookup_allowed = false;
            view.edit_rows(|old| old.clone_from(&rows));
            view.list.reset(view.rows.len());
            view.run = Some(previous_run);
        });
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    let row = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Show details for"))
            })
            .expect("tool row")
            .bounds()
    });
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position: row.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        view.update(cx, |view, cx| {
            view.set_target(host.clone(), target, "Seat".into(), Some(&seat), cx)
        });
        assert!(
            view.read(cx).rows.is_empty(),
            "target change replaces the transcript"
        );
        assert!(
            view.read(cx).list.is_following_tail(),
            "replacement follows latest"
        );
        window.dispatch_event(
            MouseUpEvent {
                position: row.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(
            view.read(cx).expanded_tool_calls.is_empty(),
            "stale row must not add an expansion"
        );
        assert!(
            view.read(cx).list.is_following_tail(),
            "stale row must not pause the new transcript"
        );
    });
}

#[gpui::test]
fn tab_reveals_a_clipped_transcript_copy_action(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let messages = (0..12)
        .map(|index| {
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: format!("Message {index} with enough text to scroll."),
                }],
            )
        })
        .collect();
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), messages);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        view.read(cx).list.set_follow_mode(gpui::FollowMode::Normal);
        view.read(cx).list.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: gpui::px(30.),
        });
        window.draw(cx).clear(cx);
        window.focus_next(cx);
    });
    window.simulate_keystrokes("shift-tab tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let viewport = view.read(cx).list.viewport_bounds();
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let copy = snapshots
            .iter()
            .find(|item| {
                item.label() == Some("Copy message 1 from Hull") && item.focused() == Some(true)
            })
            .expect("Tab focuses the first message Copy action");
        let bounds = copy.bounds();
        assert!(
            bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom(),
            "focused Copy {bounds:?} outside transcript {viewport:?}"
        );
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "One mounted transcript exercises all three outcomes and verifies unchanged message data."
)]
fn tool_card_labels_mask_credentials_and_announce_terminal_status_once(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut messages = Vec::new();
    let path = "notes sk-fixture-path-token.txt";
    for outcome in [
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "safe content".into(),
            }],
        },
        ToolOutcome::Error {
            code: "fixture".into(),
            message: "safe error".into(),
        },
        ToolOutcome::Denied {
            reason: "safe denial".into(),
        },
    ] {
        let id = ToolCallId::new();
        let call =
            ToolCall::new(id, "project.read_file", serde_json::json!({"path":path})).unwrap();
        let message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        );
        messages.push(message);
        let result = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(id, outcome))],
        );
        messages.push(result);
    }
    for outcome in [
        ToolOutcome::Error {
            code: "fixture_error".into(),
            message: "safe error".into(),
        },
        ToolOutcome::Denied {
            reason: "safe denial".into(),
        },
    ] {
        let id = ToolCallId::new();
        let call = ToolCall::new(id, "run_checks", serde_json::json!({})).unwrap();
        let message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        );
        messages.push(message);
        let result = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(id, outcome))],
        );
        messages.push(result);
    }
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), messages);
    // The five consecutive calls share one row; open it to read every call's label.
    click_label(window, "Show 5 steps");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let cards: Vec<_> = snapshots
            .iter()
            .filter_map(|item| item.label())
            .filter(|label| label.contains("details for") && label.contains("notes"))
            .collect();
        assert_eq!(cards.len(), 3);
        assert!(
            cards.iter().any(|label| label.contains("Failed")),
            "{cards:?}"
        );
        assert!(
            cards.iter().any(|label| label.contains("Denied")),
            "{cards:?}"
        );
        for label in cards {
            assert!(!label.contains("sk-fixture-path-token"));
            assert!(label.contains("[credential redacted]"));
            if label.contains("Failed") {
                assert_eq!(label.matches("Failed").count(), 1);
            }
            if label.contains("Denied") {
                assert_eq!(label.matches("Denied").count(), 1);
            }
        }
        let run_check_labels: Vec<_> = snapshots
            .iter()
            .filter_map(|item| item.label())
            .filter(|label| label.contains("details for Run checks"))
            .collect();
        assert_eq!(run_check_labels.len(), 2, "{run_check_labels:?}");
        assert!(
            run_check_labels
                .iter()
                .any(|label| label.contains("Failed"))
        );
        assert!(
            run_check_labels
                .iter()
                .any(|label| label.contains("Denied"))
        );
        for label in run_check_labels {
            assert_eq!(
                label.matches("Failed").count() + label.matches("Denied").count(),
                1
            );
            assert!(!label.contains(", status Failed"));
            assert!(!label.contains(", status Denied"));
        }
    });
    window.update(|_, cx| {
        assert!(view.read(cx).rows.iter().any(|row| row.message().content().iter().any(|block| {
            matches!(block, ContentBlock::ToolCall(call) if call.arguments().get("path").and_then(serde_json::Value::as_str) == Some(path))
        })));
    });
}

#[test]
fn file_tool_cards_preserve_safe_paths_and_only_show_valid_previews() {
    let call = ToolCall::new(
        ToolCallId::new(),
        "project.read_file",
        serde_json::json!({"path": "notes/sk-fixture-path-token/report.txt"}),
    )
    .unwrap();
    let details = tool_file_card_details(&call, None).unwrap();
    assert_eq!(
        details.title,
        "Reading notes/[credential redacted]/report.txt"
    );
    let call_id = ToolCallId::new();
    let call = ToolCall::new(
        call_id,
        "project.write_file",
        serde_json::json!({
            "path": "todo.txt",
            "content": "This write was denied.",
            "expected_hash": null
        }),
    )
    .expect("valid file tool call");
    let result = ToolResult::new(
        call_id,
        ToolOutcome::Denied {
            reason: "A project rule stopped this.".to_owned(),
        },
    );

    let details = tool_file_card_details(&call, Some(&result))
        .expect("write_file is an allowlisted file tool");
    assert_eq!(details.title, "Blocked: Write todo.txt");
    assert_eq!(
        details.preview.as_deref(),
        Some("A project rule stopped this.")
    );
    let empty_id = ToolCallId::new();
    let empty_read = ToolCall::new(
        empty_id,
        "project.read_file",
        serde_json::json!({"path":"empty.txt"}),
    )
    .expect("valid file tool call");
    let empty_result = ToolResult::new(
        empty_id,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "  \n".to_owned(),
            }],
        },
    );
    let details = tool_file_card_details(&empty_read, Some(&empty_result))
        .expect("read_file is an allowlisted file tool");
    assert_eq!(details.title, "Read empty.txt");
    assert_eq!(details.preview, None);

    let failed_id = ToolCallId::new();
    let failed_write = ToolCall::new(
        failed_id,
        "project.write_file",
        serde_json::json!({
            "path":"todo.txt",
            "content":"must not preview",
            "expected_hash":null
        }),
    )
    .expect("valid file tool call");
    let failed_result = ToolResult::new(
        failed_id,
        ToolOutcome::Error {
            code: "write_failed".to_owned(),
            message: "write failed".to_owned(),
        },
    );
    let details = tool_file_card_details(&failed_write, Some(&failed_result))
        .expect("write_file is an allowlisted file tool");
    assert_eq!(details.title, "Write todo.txt");
    assert_eq!(details.preview, None);

    let invalid_path = ToolCall::new(
        ToolCallId::new(),
        "project.read_file",
        serde_json::json!({"path":"../private.txt"}),
    )
    .expect("tool call construction accepts untrusted paths");
    assert!(tool_file_card_details(&invalid_path, None).is_none());
}

fn team_card(
    name: &str,
    arguments: serde_json::Value,
    outcome: Option<ToolOutcome>,
) -> super::super::presentation::ToolFileCardDetails {
    let id = ToolCallId::new();
    let call = ToolCall::new(id, name, arguments).expect("valid tool call");
    let result = outcome.map(|outcome| ToolResult::new(id, outcome));
    tool_file_card_details(&call, result.as_ref()).expect("team tools get a summary")
}

fn text_success(text: &str) -> Option<ToolOutcome> {
    Some(ToolOutcome::Success {
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    })
}

#[test]
fn send_message_row_says_sent_and_never_delivered() {
    let args = serde_json::json!({"to": "Garden lead", "text": "Plant tomatoes"});
    let receipt =
        |recipient: &str| text_success(&serde_json::json!({"recipient": recipient}).to_string());
    let queued = team_card("send_message", args.clone(), receipt("Garden lead"));
    assert_eq!(queued.title, "Sent to Garden lead");
    assert_eq!(queued.preview.as_deref(), Some("\"Plant tomatoes\""));
    let named_by_result = team_card(
        "send_message",
        serde_json::json!({"project_id": "p", "seat_id": "s", "text": "Say hi"}),
        receipt("Greeting Helper"),
    );
    assert_eq!(named_by_result.title, "Sent to Greeting Helper");
    let unknown = team_card(
        "send_message",
        args.clone(),
        text_success("Message accepted for delivery to Garden lead."),
    );
    assert_eq!(unknown.title, "Message to Garden lead");
    assert_eq!(unknown.preview.as_deref(), Some("\"Plant tomatoes\""));
    let waiting = team_card("send_message", args.clone(), None);
    assert_eq!(waiting.preview.as_deref(), Some("\"Plant tomatoes\""));
    let failed = team_card(
        "send_message",
        args,
        Some(ToolOutcome::Error {
            code: "unknown_recipient".into(),
            message: "No seat named Garden lead.".into(),
        }),
    );
    assert_eq!(
        failed.preview.as_deref(),
        Some("Couldn't send: No seat named Garden lead. · \"Plant tomatoes\"")
    );
    let failed_without_name = team_card(
        "send_message",
        serde_json::json!({"project_id": "p", "text": "Plant tomatoes"}),
        Some(ToolOutcome::Error {
            code: "unknown_recipient".into(),
            message: "No unique recipient matches `the project lead`.".into(),
        }),
    );
    assert_eq!(failed_without_name.title, "Message to the project lead");
    assert_eq!(
        failed_without_name.preview.as_deref(),
        Some("Couldn't send: No unique recipient matches `the project lead`. · \"Plant tomatoes\"")
    );
}

#[gpui::test]
fn structured_handoff_row_opens_its_recipient_at_the_handoff(cx: &mut gpui::TestAppContext) {
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    let outcome = text_success(
        &serde_json::json!({
            "recipient": "Reviewer",
            "project": project,
            "seat": seat,
            "task": task,
            "message": "Message accepted for delivery. Do not resend while waiting for a reply.",
        })
        .to_string(),
    )
    .unwrap();
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let id = ToolCallId::new();
    let call = ToolCall::new(
        id,
        "send_message",
        serde_json::json!({"to": "Reviewer", "project_id": project, "text": "Please review the release notes"}),
    )
    .unwrap();
    let messages = vec![
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        ),
        Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(id, outcome))],
        ),
    ];
    let (_executor, view, window) = mount_tool_history(cx, root.path(), messages);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let events = opened.clone();
    window.update(|_, cx| {
        cx.subscribe(
            &view,
            move |_, event: &crate::transcript::TranscriptEvent, _| {
                events.borrow_mut().push(event.clone());
            },
        )
        .detach();
    });
    let open = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.visible() && item.label() == Some("Open Reviewer"))
            .expect("a delivered handoff offers to open its recipient")
            .bounds()
    });
    window.simulate_click(open.center(), gpui::Modifiers::default());
    assert_eq!(
        *opened.borrow(),
        vec![crate::transcript::TranscriptEvent::OpenSeatRequested {
            project: Some(project),
            seat,
            task: Some(task),
        }]
    );
    assert!(
        view.read_with(window, |view, _| view.expanded_tool_calls.is_empty()),
        "opening the recipient does not also expand the row"
    );
}

fn shell_round(command: &str, outcome: Option<ToolOutcome>) -> (ToolCallId, Vec<Message>) {
    let id = ToolCallId::new();
    let call = ToolCall::new(id, "shell", serde_json::json!({ "command": command })).unwrap();
    let mut messages = vec![Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(call)],
    )];
    if let Some(outcome) = outcome {
        messages.push(Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(id, outcome))],
        ));
    }
    (id, messages)
}

fn shell_page(exit_code: i32, output: &str) -> String {
    serde_json::json!({
        "task_id": "task", "status": if exit_code == 0 { "completed" } else { "failed" },
        "exit_code": exit_code, "detail": null, "cleanup_complete": null, "output": output,
        "next_offset": output.len(), "has_more": false, "gap": false,
    })
    .to_string()
}

fn visible_labels(
    window: &mut gpui::VisualTestContext,
) -> Vec<(String, gpui::Bounds<gpui::Pixels>)> {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .filter(|item| item.visible())
            .filter_map(|item| Some((item.label()?.to_owned(), item.bounds())))
            .collect()
    })
}

/// Every labelled element, including tool output still springing open.
fn rendered_labels(window: &mut gpui::VisualTestContext) -> Vec<String> {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .filter_map(|item| Some(item.label()?.to_owned()))
            .collect()
    })
}

fn click_label(window: &mut gpui::VisualTestContext, prefix: &str) {
    let labels = visible_labels(window);
    let (_, bounds) = labels
        .iter()
        .find(|(label, _)| label.starts_with(prefix))
        .unwrap_or_else(|| panic!("no visible {prefix:?} in {labels:?}"));
    window.simulate_click(bounds.center(), gpui::Modifiers::default());
}

#[gpui::test]
fn consecutive_tool_calls_share_one_row_that_opens_in_order(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
    });
    let root = tempfile::tempdir().unwrap();
    let success = |output: &str| ToolOutcome::Success {
        content: vec![ContentBlock::Text {
            text: shell_page(0, output),
        }],
    };
    let mut messages = Vec::new();
    messages.extend(shell_round("git status --short", Some(success("clean"))).1);
    let read = ToolCallId::new();
    messages.push(Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(
            ToolCall::new(
                read,
                "project.read_file",
                serde_json::json!({"path":"README.md"}),
            )
            .unwrap(),
        )],
    ));
    messages.push(Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            read,
            success("# Readme"),
        ))],
    ));
    let failure = ToolOutcome::Error {
        code: "process_failed".into(),
        message: format!(
            "authorized process exited unsuccessfully\nRetained output page: {}",
            shell_page(1, "lint: 2 problems")
        ),
    };
    messages.extend(shell_round("npm run lint", Some(failure)).1);
    messages.push(Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "Lint found two problems.".into(),
        }],
    ));
    messages.extend(shell_round("npm run lint -- --fix", Some(success("fixed"))).1);
    let (_executor, _view, window) = mount_tool_history(test_cx, root.path(), messages);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(600.)));

    let labels = visible_labels(window);
    let has = |labels: &[(String, _)], prefix: &str| {
        labels.iter().any(|(label, _)| label.starts_with(prefix))
    };
    assert!(
        has(
            &labels,
            "Show 3 steps: 1 failed · Ran 2 commands, read 1 file"
        ),
        "{labels:?}"
    );
    assert!(
        !has(&labels, "Show details for Ran npm run lint · Failed"),
        "the group summary shows the failure without a second activity row"
    );
    assert!(
        !has(&labels, "Show details for Ran git status --short"),
        "{labels:?}"
    );
    assert!(
        !has(&labels, "Show details for Read README.md"),
        "{labels:?}"
    );
    assert!(
        has(&labels, "Show details for Ran npm run lint -- --fix"),
        "a call after assistant prose starts its own row"
    );

    click_label(window, "Show 3 steps");
    let labels = visible_labels(window);
    let top = |prefix: &str| {
        labels
            .iter()
            .find(|(label, _)| label.starts_with(prefix))
            .unwrap_or_else(|| panic!("no {prefix:?} in {labels:?}"))
            .1
            .top()
    };
    assert!(has(&labels, "Hide 3 steps"), "{labels:?}");
    assert!(top("Show details for Ran git status") < top("Show details for Read README.md"));
    assert!(top("Show details for Read README.md") < top("Show details for Ran npm run lint ·"));

    click_label(window, "Show details for Ran npm run lint ·");
    let labels = rendered_labels(window);
    let output = labels
        .iter()
        .find(|label| label.contains("lint: 2 problems"))
        .unwrap_or_else(|| panic!("the failed command's saved output in {labels:?}"));
    assert!(output.starts_with("Exit code 1\n"), "{output:?}");
}

#[gpui::test]
fn running_shell_row_shows_a_safe_summary_elapsed_time_and_latest_output(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (id, messages) = shell_round(
        "API_TOKEN=sk-fixture-shell-token cargo test --workspace\nrm -rf target/secret-step",
        None,
    );
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), messages);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(600.)));
    let set_live = |window: &mut gpui::VisualTestContext, output: &str| {
        let output = output.to_owned();
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                std::rc::Rc::make_mut(&mut view.live_shell).insert(
                    id,
                    hull_runtime::LiveShellOutput {
                        elapsed: std::time::Duration::from_secs(252),
                        output,
                        truncated: false,
                    },
                );
                cx.notify();
            });
        });
    };
    set_live(window, "");
    let label = visible_labels(window)
        .into_iter()
        .map(|(label, _)| label)
        .find(|label| label.starts_with("Show details for Running"))
        .expect("running shell row");
    assert!(label.ends_with("… · 4m 12s, status Running"), "{label:?}");
    assert!(!label.contains("sk-fixture-shell-token"), "{label:?}");
    assert!(!label.contains("secret-step"), "{label:?}");

    click_label(window, "Show details for Running");
    assert!(
        rendered_labels(window)
            .iter()
            .any(|label| label == "No output yet"),
        "a quiet command still shows it is running"
    );
    set_live(window, "Compiling hull-app\nlatest line");
    let output = rendered_labels(window)
        .into_iter()
        .find(|label| label.contains("latest line"))
        .expect("latest output while running");
    assert!(output.starts_with("Compiling hull-app"), "{output:?}");
}

#[gpui::test]
fn tool_group_keeps_interleaved_thinking_in_order(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
    });
    let root = tempfile::tempdir().unwrap();
    let success = ToolOutcome::Success {
        content: vec![ContentBlock::Text {
            text: shell_page(0, "ok"),
        }],
    };
    let mut messages = Vec::new();
    for command in ["echo a1", "echo a2", "echo b", "echo c1", "echo c2"] {
        let mut round = shell_round(command, Some(success.clone())).1;
        if command == "echo b" || command == "echo c1" {
            round[0] = round[0].clone().with_reasoning_summary("Thinking it over.");
        }
        messages.extend(round);
    }
    // Thinking before the answer ends the stretch; the answer itself stays outside it.
    messages.push(
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "All five ran.".into(),
            }],
        )
        .with_reasoning_summary("Wrapping up."),
    );
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), messages);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(600.)));

    let labels = visible_labels(window);
    assert!(
        labels
            .iter()
            .any(|(label, _)| label.starts_with("Show 8 steps")),
        "{labels:?}"
    );
    assert!(
        !labels
            .iter()
            .any(|(label, _)| label.starts_with("Show thinking"))
    );
    click_label(window, "Show 8 steps");
    let labels = visible_labels(window);
    let tops = |prefix: &str| {
        let mut tops: Vec<_> = labels
            .iter()
            .filter(|(label, _)| label.starts_with(prefix))
            .map(|(_, bounds)| bounds.top())
            .collect();
        tops.sort_by(|a, b| a.partial_cmp(b).unwrap());
        tops
    };
    let thinking = tops("Show thinking summary");
    let single = tops("Show details for Ran echo b");
    assert_eq!(thinking.len(), 3, "{labels:?}");
    assert_eq!(single.len(), 1, "{labels:?}");
    assert!(thinking[0] < single[0] && single[0] < thinking[1]);
    assert!(
        tops("Show details for Ran echo c2")[0] < thinking[2],
        "the last thought follows the last call"
    );
    click_label(window, "Hide 8 steps");
    assert!(
        !visible_labels(window)
            .iter()
            .any(|(label, _)| label.starts_with("Show thinking"))
    );

    // While the run goes on, the same row says what is happening instead of adding another.
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.edit_rows(|rows| rows.truncate(rows.len() - 1));
            view.list.reset(view.rows.len());
            view.run = view.rows.last().map(|row| row.run);
            view.provisional_reasoning = "Still going.".into();
            cx.notify();
        });
    });
    let labels = visible_labels(window);
    assert!(
        labels
            .iter()
            .any(|(label, _)| label == "Show 7 steps: Thinking · 5 done"),
        "{labels:?}"
    );
    assert!(
        !labels
            .iter()
            .any(|(label, _)| label.starts_with("Show thinking")),
        "{labels:?}"
    );
}

#[gpui::test]
fn thinking_row_stays_closed_until_opened_and_keeps_its_place_before_the_tools(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
    });
    let root = tempfile::tempdir().unwrap();
    let (_, mut messages) = shell_round(
        "git status --short",
        Some(ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: shell_page(0, "clean"),
            }],
        }),
    );
    messages[0] = messages[0]
        .clone()
        .with_reasoning_summary("**Checking the tree**\n\nLooking at what changed first.");
    let (_executor, _view, window) = mount_tool_history(test_cx, root.path(), messages);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(600.)));

    click_label(window, "Show 2 steps: Thought, ran 1 command");
    let labels = visible_labels(window);
    let top = |prefix: &str| {
        labels
            .iter()
            .find(|(label, _)| label.starts_with(prefix))
            .unwrap_or_else(|| panic!("no {prefix:?} in {labels:?}"))
            .1
            .top()
    };
    assert!(top("Show thinking summary") < top("Show details for Ran git status"));
    assert!(window.debug_bounds("transcript-thinking-summary").is_none());

    click_label(window, "Show thinking summary");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.debug_bounds("transcript-thinking-summary").is_some());
    assert!(
        visible_labels(window)
            .iter()
            .any(|(label, _)| label.starts_with("Hide thinking summary"))
    );

    click_label(window, "Hide thinking summary");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window.debug_bounds("transcript-thinking-summary").is_none(),
        "closed Thinking leaves the tree once it has shut"
    );
}
