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
        view.rows = blocks
            .into_iter()
            .map(|block| TranscriptRow {
                run,
                kind: TranscriptRowKind::Block(block),
            })
            .collect();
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
            view.rows = rows;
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
    let queued = team_card(
        "send_message",
        args.clone(),
        text_success("Message accepted for delivery to Garden lead (seat s, task t)."),
    );
    assert_eq!(queued.title, "Sent to Garden lead");
    assert_eq!(queued.preview.as_deref(), Some("\"Plant tomatoes\""));
    let named_by_result = team_card(
        "send_message",
        serde_json::json!({"project_id": "p", "seat_id": "s", "text": "Say hi"}),
        text_success("Message accepted for delivery to Greeting Helper (seat s, task t)."),
    );
    assert_eq!(named_by_result.title, "Sent to Greeting Helper");
    let delimiter_in_name = team_card(
        "send_message",
        serde_json::json!({"project_id": "p", "seat_id": "s", "text": "Say hi"}),
        text_success(
            "Message accepted for delivery to Helper (seat captain); reviewer (seat s, task t).",
        ),
    );
    assert_eq!(
        delimiter_in_name.title,
        "Sent to Helper (seat captain); reviewer"
    );
    let sent = team_card(
        "send_message",
        args.clone(),
        text_success("Message sent to Garden lead."),
    );
    assert_eq!(sent.title, "Sent to Garden lead");
    assert_eq!(sent.preview.as_deref(), Some("\"Plant tomatoes\""));
    let unknown = team_card(
        "send_message",
        args.clone(),
        text_success("The recipient has not yet accepted for delivery."),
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
    assert_handoff_row_opens_recipient(
        cx,
        project,
        seat,
        task,
        text_success(&serde_json::json!({
            "recipient": "Reviewer",
            "project": project,
            "seat": seat,
            "task": task,
            "message": "Message accepted for delivery. Do not resend while waiting for a reply.",
        }).to_string()).unwrap(),
    );
}

#[gpui::test]
fn legacy_handoff_row_opens_its_recipient_at_the_handoff(cx: &mut gpui::TestAppContext) {
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    assert_handoff_row_opens_recipient(
        cx,
        project,
        seat,
        task,
        text_success(&format!(
            "Message accepted for delivery to Reviewer (seat {seat}, task {task}). Do not resend while waiting for a reply."
        )).unwrap(),
    );
}

fn assert_handoff_row_opens_recipient(
    cx: &mut gpui::TestAppContext,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    outcome: ToolOutcome,
) {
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
