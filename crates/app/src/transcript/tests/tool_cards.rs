use super::*;
use crate::theme::ActiveHullTheme as _;
use std::time::Duration;

pub(super) fn mount_tool_history<'a>(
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
    let mounted = std::rc::Rc::<std::cell::OnceCell<gpui::Entity<TranscriptView>>>::default();
    let slot = mounted.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let view = gpui::AppContext::new(cx, |cx| {
            let mut view = TranscriptView::new(host, target, "Hull".into(), None, window, cx);
            view.load_tasks.clear();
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
        slot.set(view.clone()).ok();
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = mounted.get().unwrap().clone();
    (executor, view, window)
}

#[gpui::test]
fn tool_card_labels_mask_credentials_and_announce_terminal_status_once(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    // Opened steps are read at once; a reveal at progress 0 paints nothing.
    test_cx.update(|cx| cx.set_reduce_motion(true));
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
        assert!(view.read(cx).rows.iter().any(|row| row.message().into_iter().flat_map(|message| message.content()).any(|block| {
            matches!(block, ContentBlock::ToolCall(call) if call.arguments().get("path").and_then(serde_json::Value::as_str) == Some(path))
        })));
    });
}

#[gpui::test]
fn moved_command_stays_running_after_the_turn_until_exit_or_stop(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let id = ToolCallId::new();
    let call = ToolCall::new(id, "shell", serde_json::json!({"command":"make test"})).unwrap();
    let handoff = text_success(r#"{"task_id":"job","status":"running","output":"early"}"#).unwrap();
    let messages = vec![
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        ),
        Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(id, handoff))],
        ),
        Message::from_text(Role::Assistant, "I’ll use the new filename."),
    ];
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), messages);
    let show = |window: &mut gpui::VisualTestContext, running: bool, results: Vec<ToolResult>| {
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                let run = view.rows[0].run;
                let mut loaded = super::super::LoadedTranscriptRun::new(
                    SeatTranscriptRun {
                        run,
                        state: Some(hull_core::RunState::Completed),
                        error: None,
                        task: None,
                        user_messages: vec![],
                        started_at: hull_core::Timestamp::now(),
                        fresh_start: None,
                        shell_completion_source: None,
                    },
                    0,
                );
                if running {
                    loaded.shell_activity.running.insert("job".into());
                }
                loaded.shell_activity.results = results;
                view.loaded_runs = vec![loaded];
                view.edit_rows(|_| ());
                cx.notify();
            })
        });
        visible_labels(window)
            .into_iter()
            .find(|(label, _)| label.contains("details for") && label.contains("make test"))
            .unwrap()
            .0
    };
    let running = show(window, true, vec![]);
    assert!(
        running.contains("Running make test") && running.ends_with("status Running"),
        "{running}"
    );
    let failed = ToolResult::new(
        id,
        ToolOutcome::Error {
            code: "shell_failed".into(),
            message: "exit 7".into(),
        },
    );
    assert!(show(window, false, vec![failed]).ends_with("Failed"));
    assert!(show(window, false, vec![]).contains("Stopped make test"));
}

#[gpui::test]
fn only_web_search_results_offer_links(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_reduce_motion(true));
    let found = serde_json::json!({
        "query": "q", "status": "success", "content_notice": "untrusted", "attempts": [],
        "results": [{"title": "Docs", "url": "https://docs.rs/url", "provider": "exa"}],
    });
    for (name, linked) in [("web_search", true), ("mcp__notes__find", false)] {
        let root = tempfile::tempdir().unwrap();
        let id = ToolCallId::new();
        let call = ToolCall::new(id, name, serde_json::json!({"query": "q"})).unwrap();
        let outcome = text_success(&found.to_string()).unwrap();
        let (_executor, _view, window) = mount_tool_history(
            test_cx,
            root.path(),
            vec![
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
            ],
        );
        click_label(
            window,
            "Show details for Web search · 1 result, status Done",
        );
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            window.debug_bounds("research-link-0").is_some(),
            linked,
            "{name}"
        );
    }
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

pub(super) fn visible_labels(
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

fn click_label(window: &mut gpui::VisualTestContext, prefix: &str) {
    let labels = visible_labels(window);
    let (_, bounds) = labels
        .iter()
        .find(|(label, _)| label.starts_with(prefix))
        .unwrap_or_else(|| panic!("no visible {prefix:?} in {labels:?}"));
    window.simulate_click(bounds.center(), gpui::Modifiers::default());
}

#[gpui::test]
fn find_counts_and_selects_matches_across_messages(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let mut messages = ["**zed** and zed", "no match here", "`zed` last"]
        .map(|text| Message::from_text(Role::Assistant, text.to_owned()))
        .to_vec();
    // Typed text is searched at once, while the Markdown above it is still parsing.
    messages.push(Message::from_text(Role::User, "a typed zed".to_owned()));
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), messages);
    for width in [1280., 350.] {
        window.simulate_resize(gpui::size(gpui::px(width), gpui::px(700.)));
        window.update(|window, cx| window.draw(cx).clear(cx));
        let before = view.read_with(window, |view, _| {
            (view.list.viewport_bounds(), view.list.bounds_for_item(0))
        });
        window.update(|window, cx| view.update(cx, |view, cx| view.open_find(window, cx)));
        window.update(|window, cx| window.draw(cx).clear(cx));
        let panel = window.debug_bounds("chat-find").unwrap();
        let pane = window.debug_bounds("transcript-view").unwrap();
        assert_eq!(
            panel.right(),
            pane.right() - gpui::px(crate::theme::spacing::MD)
        );
        assert_eq!(panel.size.width, gpui::px((width - 32.).min(372.)));
        assert_eq!(panel.size.height, gpui::px(40.));
        view.read_with(window, |view, _| {
            assert_eq!(
                before,
                (view.list.viewport_bounds(), view.list.bounds_for_item(0))
            )
        });
        window.update(|window, cx| view.update(cx, |view, cx| view.close_find(window, cx)));
    }
    window.update(|window, cx| view.update(cx, |view, cx| view.open_find(window, cx)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_input("zed");
    window.run_until_parked();
    let selected = |window: &mut gpui::VisualTestContext| {
        window.update(|_, cx| {
            let results = view.read(cx).find.as_ref().unwrap().results.clone();
            let rows: Vec<_> = results.matches.iter().map(|item| item.row).collect();
            assert_eq!(
                rows,
                [0, 0, 2, 3],
                "each message's matches stay in reading order"
            );
            results.selected
        })
    };
    assert_eq!(selected(window), 0);
    for (key, expected) in [
        ("enter", 1),
        ("shift-enter", 0),
        ("shift-enter", 3),
        ("enter", 0),
    ] {
        window.simulate_keystrokes(key);
        window.run_until_parked();
        assert_eq!(selected(window), expected);
    }
}

#[gpui::test]
fn a_long_code_block_is_coloured_after_it_first_draws(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let code = "fn main() { let total = 1; }\n".repeat(200);
    let message = Message::from_text(Role::Assistant, format!("```rust\n{code}```"));
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), vec![message]);
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    window.update(|_, cx| {
        let controls = &view.read(cx).code_scroll_controls;
        let coloured = controls.values().any(|control| {
            control
                .syntax
                .borrow()
                .as_ref()
                .is_some_and(|syntax| !syntax.styles.is_empty())
        });
        assert!(coloured, "the background pass fills in the colours");
    });
}

/// The shimmer marks only the call that is running, and costs no render: once the chat has
/// drawn, nothing in it asks for another frame.
#[gpui::test]
fn a_running_label_shimmers_without_redrawing_the_chat(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let call = |command: &str| {
        ToolCall::new(
            ToolCallId::new(),
            "shell",
            serde_json::json!({ "command": command }),
        )
        .unwrap()
    };
    let (done, running) = (call("true"), call("make"));
    let result = |call: &ToolCall| {
        Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                call.id(),
                text_success("done").expect("a success"),
            ))],
        )
    };
    let finished = result(&running);
    let mut messages = vec![
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![
                ContentBlock::ToolCall(done.clone()),
                ContentBlock::ToolCall(running),
            ],
        ),
        result(&done),
    ];
    messages.extend((0..100).map(|line| Message::from_text(Role::User, format!("line {line}"))));
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), messages);
    // Where the settled chat painted a shimmer. A shimmer that redraws never settles.
    let shimmers = |window: &mut gpui::VisualTestContext| {
        for frame in 0.. {
            assert!(frame < 200, "the chat keeps asking for frames");
            window.executor().advance_clock(Duration::from_millis(16));
            window.run_until_parked();
            if window.update(|window, cx| window.simulate_next_frame(cx)) == 0 {
                break;
            }
        }
        window.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            let mark = gpui::Hsla::from(cx.hull_theme().bg).opacity(1.0 / 255.0);
            window
                .painted_quads()
                .iter()
                .filter(|quad| quad.background == gpui::Background::from(mark))
                .map(|quad| quad.bounds.origin.y.0)
                .collect::<Vec<_>>()
        })
    };
    let show_running = |window: &mut gpui::VisualTestContext| {
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.list.pause_following_tail();
                view.list.scroll_to(gpui::ListOffset::default());
                cx.notify();
            })
        });
    };
    show_running(window);
    let closed = shimmers(window);
    assert_eq!(
        closed.len(),
        1,
        "the stretch's row stands for the running call"
    );

    window.update(|_, cx| view.update(cx, |view, _| view.list.scroll_to_end()));
    assert_eq!(shimmers(window), [] as [f32; 0], "scrolled away");
    show_running(window);

    click_label(window, "Show 2 steps");
    let open = shimmers(window);
    assert_eq!(open.len(), 1, "not the header as well as the call");
    assert!(open[0] > closed[0], "the running call, below the header");

    let light = gpui::WindowAppearance::Light;
    window.update(|_, cx| cx.set_global(crate::theme::Theme::for_appearance(light, true)));
    assert!(shimmers(window).is_empty(), "still under Increase contrast");
    window.update(|_, cx| cx.set_global(crate::theme::Theme::for_appearance(light, false)));
    window.update(|_, cx| cx.set_reduce_motion(true));
    assert!(shimmers(window).is_empty(), "still under Reduce Motion");
    window.update(|_, cx| cx.set_reduce_motion(false));
    assert_eq!(shimmers(window).len(), 1);

    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let run = view.rows[0].run;
            view.edit_rows(|rows| {
                rows.insert(
                    2,
                    TranscriptRow {
                        run,
                        kind: TranscriptRowKind::Block(TranscriptMessageBlock {
                            sequence: 103,
                            message: finished,
                            committed_at: None,
                        }),
                    },
                )
            });
            view.list.reset(view.rows.len());
            cx.notify();
        })
    });
    show_running(window);
    assert!(shimmers(window).is_empty(), "a finished row stays still");
}
