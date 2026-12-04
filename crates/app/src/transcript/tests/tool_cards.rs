use super::*;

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
fn tab_reveals_code_copy_above_the_transcript_viewport(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let body = format!("```rust\n{}\n```", "let value = 42;\n".repeat(30));
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text { text: body }],
    );
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), vec![message]);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        view.read(cx).list.set_follow_mode(gpui::FollowMode::Normal);
        view.read(cx).list.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: gpui::px(100.),
        });
        window.draw(cx).clear(cx);
        let focus = view
            .read(cx)
            .code_scroll_controls
            .values()
            .next()
            .unwrap()
            .focus
            .clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| window.focus_prev(cx));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let viewport = view.read(cx).list.viewport_bounds();
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let copy = snapshots
            .iter()
            .find(|item| {
                item.label() == Some("Copy code block 1 from Hull") && item.focused() == Some(true)
            })
            .expect("Shift-Tab focuses code Copy");
        let bounds = copy.bounds();
        assert!(
            bounds.top() >= viewport.top() + gpui::px(crate::theme::spacing::XXS)
                && bounds.bottom() <= viewport.bottom() - gpui::px(crate::theme::spacing::XXS),
            "focused code Copy {bounds:?} outside transcript {viewport:?}"
        );
    });
}

#[gpui::test]
fn tab_reveals_code_copy_below_the_transcript_viewport(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let body = format!(
        "{}\n```rust\nlet value = 42;\n```",
        "Visible lead text.\n\n".repeat(30)
    );
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text { text: body }],
    );
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), vec![message]);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        view.read(cx).list.set_follow_mode(gpui::FollowMode::Normal);
        view.read(cx).list.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: gpui::px(0.),
        });
        window.draw(cx).clear(cx);
        window.focus_next(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| window.focus_next(cx));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let viewport = view.read(cx).list.viewport_bounds();
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let copy = snapshots
            .iter()
            .find(|item| {
                item.label() == Some("Copy code block 1 from Hull") && item.focused() == Some(true)
            })
            .expect("Tab focuses code Copy");
        let bounds = copy.bounds();
        assert!(
            bounds.top() >= viewport.top() + gpui::px(crate::theme::spacing::XXS)
                && bounds.bottom() <= viewport.bottom() - gpui::px(crate::theme::spacing::XXS),
            "focused code Copy {bounds:?} outside transcript {viewport:?}"
        );
    });
}

#[gpui::test]
fn code_fences_number_lines_and_highlight_supported_languages(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "```rust\nlet number = 42;\nprintln!(\"{number}\");\n```\n```unknown_hull_language\nplain text\n```".into(),
        }],
    );
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), vec![message]);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let highlighter = gpui_kit::base::text::TextViewDefaults::global(cx)
            .code_block_highlighter()
            .unwrap();
        let controls = &view.read(cx).code_scroll_controls;
        let rust = controls
            .values()
            .find(|control| control.block.lang().as_deref() == Some("rust"))
            .unwrap();
        assert_eq!(rust.line_numbers.as_ref(), "1\n2");
        assert!(!rust.block.highlighted_styles(&highlighter).is_empty());
        let unknown = controls
            .values()
            .find(|control| control.block.lang().as_deref() == Some("unknown_hull_language"))
            .unwrap();
        assert_eq!(unknown.line_numbers.as_ref(), "1");
        assert!(
            unknown
                .block
                .highlighted_styles(&highlighter)
                .iter()
                .all(|(_, style)| *style == gpui::HighlightStyle::default())
        );
        assert_eq!(unknown.block.code().as_ref(), "plain text");
    });
}

#[gpui::test]
fn large_code_stays_complete_and_has_a_plain_text_notice(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let code = "let value = 42; ".repeat(1100);
    let body = format!("```rust\n{code}\n```");
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text { text: body }],
    );
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), vec![message]);
    let copy = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let control = view.read(cx).code_scroll_controls.values().next().unwrap();
        assert!(control.large);
        assert!(control.line_numbers.is_empty());
        assert_eq!(control.block.code().as_ref(), code);
        let highlighter = gpui_kit::base::text::TextViewDefaults::global(cx)
            .code_block_highlighter()
            .unwrap();
        assert!(control.block.highlighted_styles(&highlighter).is_empty());
        assert!(control.scroll.max_offset().x > gpui::px(0.));
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Large block shown as plain text"))
        );
        snapshots
            .into_iter()
            .find(|item| item.label() == Some("Copy code block 1 from Hull"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(copy.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(code.as_str())
        )
    });
}

#[gpui::test]
fn long_code_scrolls_with_keyboard(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.bind_keys(crate::transcript::code_scroll_bindings());
    });
    let root = tempfile::tempdir().unwrap();
    let body = format!("```rust\n{}\n```", "wide_code_".repeat(300));
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text { text: body }],
    );
    let (_executor, view, window) = mount_tool_history(test_cx, root.path(), vec![message]);
    let scroll = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let control = view.read(cx).code_scroll_controls.values().next().unwrap();
        let scroll = control.scroll.clone();
        let focus = control.focus.clone();
        assert!(scroll.max_offset().x > gpui::px(0.));
        focus.focus(window, cx);
        scroll
    });
    window.simulate_keystrokes("right");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(scroll.offset().x < gpui::px(0.));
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

#[gpui::test]
fn narrow_tool_result_scrolls_to_its_last_line_and_can_collapse(
    test_cx: &mut gpui::TestAppContext,
) {
    const TAIL: &str = "Final safe line: checks complete.";
    const SYNTHETIC_CREDENTIAL: &str = "sk-fixture-output-token";
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let call = ToolCallId::new();
    let messages = [
        (
            Role::Assistant,
            ContentBlock::ToolCall(
                ToolCall::new(call, "run_checks", serde_json::json!({})).unwrap(),
            ),
        ),
        (
            Role::Tool,
            ContentBlock::ToolResult(ToolResult::new(
                call,
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: format!(
                            "{}Fixture credential: {SYNTHETIC_CREDENTIAL}\n{TAIL}",
                            "A check passed.\n".repeat(40)
                        ),
                    }],
                },
            )),
        ),
    ]
    .into_iter()
    .map(|(role, block)| Message::new(MessageId::new(), role, vec![block]))
    .collect();
    let (_executor, _, window) = mount_tool_history(test_cx, root.path(), messages);
    window.simulate_resize(gpui::size(gpui::px(760.0), gpui::px(480.0)));
    assert_narrow_tool_result_round_trip(window, TAIL, SYNTHETIC_CREDENTIAL);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "One mounted transcript probes both kinds of details toggle."
)]
fn mid_transcript_details_toggles_keep_the_visible_anchor(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut messages = Vec::new();
    for index in 0..44 {
        let block = ContentBlock::Text {
            text: format!("Transcript context {index}"),
        };
        messages.push(Message::new(MessageId::new(), Role::Assistant, vec![block]));
        if index == 14 {
            let call = ToolCallId::new();
            messages.push(Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::ToolCall(
                    ToolCall::new(call, "run_checks", serde_json::json!({})).unwrap(),
                )],
            ));
            messages.push(Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(ToolResult::new(
                    call,
                    ToolOutcome::Success {
                        content: vec![ContentBlock::Text {
                            text: "A check passed.\n".repeat(14),
                        }],
                    },
                ))],
            ));
        }
        if index == 28 {
            let text = serde_json::json!({
                "query": "fixture", "status": "success", "attempts": [], "content_notice": "Untrusted",
                "results": [{"title": "Guide", "provider": "Fixture", "snippet": "Mounted research details"}]
            }).to_string();
            messages.push(Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(ToolResult::new(
                    ToolCallId::new(),
                    ToolOutcome::Success {
                        content: vec![ContentBlock::Text { text }],
                    },
                ))],
            ));
        }
    }
    let (_executor, view, window) = mount_tool_history(cx, root.path(), messages);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    let mut observations = Vec::new();
    for (context, title) in [
        ("Transcript context 13", "Run Checks"),
        ("Transcript context 27", "Web search"),
    ] {
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                let index = view.rows.iter().position(|row| matches!(&row.kind,
                    TranscriptRowKind::Block(block) if message_text(&block.message) == context
                )).expect("preceding context row");
                view.list.pause_following_tail();
                view.list.scroll_to(gpui::ListOffset {
                    item_ix: index,
                    offset_in_item: gpui::px(0.),
                });
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        let toggle = |window: &mut gpui::VisualTestContext, verb: &str| {
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
                let items = gpui_kit::base::test_support::snapshots(window);
                items
                    .iter()
                    .find(|item| {
                        item.visible()
                            && item.label().is_some_and(|label| {
                                label.starts_with(verb) && label.contains(title)
                            })
                            && window.bounds().contains(&item.bounds().center())
                    })
                    .unwrap_or_else(|| {
                        panic!(
                            "{verb} {title} not visible: {:?}",
                            items
                                .iter()
                                .filter_map(|item| item.label())
                                .collect::<Vec<_>>()
                        )
                    })
                    .bounds()
            })
        };
        let collapsed = toggle(window, "Show details for");
        let following = window.update(|_, cx| view.read(cx).list.is_following_tail());
        window.simulate_click(collapsed.center(), gpui::Modifiers::default());
        let expanded = toggle(window, "Hide details for");
        let expanded_following = window.update(|_, cx| view.read(cx).list.is_following_tail());
        window.simulate_click(expanded.center(), gpui::Modifiers::default());
        let closed = toggle(window, "Show details for");
        let closed_following = window.update(|_, cx| view.read(cx).list.is_following_tail());
        if title == "Run Checks" {
            let viewport = window.update(|_, cx| view.read(cx).list.viewport_bounds());
            let gutter = gpui::px(crate::theme::spacing::LG);
            assert_eq!(collapsed.left(), viewport.left() + gutter);
            assert_eq!(collapsed.right(), viewport.right() - gutter);
            assert_eq!(collapsed.size, expanded.size);
            assert_eq!(collapsed.size, closed.size);
        }
        observations.push((
            title,
            collapsed.top(),
            expanded.top(),
            closed.top(),
            following,
            expanded_following,
            closed_following,
        ));
    }
    eprintln!("Mid-transcript anchor observations: {observations:?}");
    for (title, before, expanded, closed, following, expanded_following, closed_following) in
        observations
    {
        assert!(
            (expanded - before).abs() <= gpui::px(1.) && (closed - before).abs() <= gpui::px(1.),
            "{title} shifted from {before:?} to {expanded:?} to {closed:?}"
        );
        assert!(
            !following && !expanded_following && !closed_following,
            "{title} changed paused following state"
        );
    }
}

fn assert_narrow_tool_result_round_trip(
    window: &mut gpui::VisualTestContext,
    tail: &str,
    synthetic_credential: &str,
) {
    use gpui_kit::base::test_support::snapshots;
    let action = |window: &mut gpui::VisualTestContext, label: &str| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let items = snapshots(window);
            items
                .iter()
                .find(|item| {
                    item.visible()
                        && item.label().is_some_and(|text| text.starts_with(label))
                        && window.bounds().contains(&item.bounds().center())
                })
                .unwrap_or_else(|| {
                    panic!(
                        "{label} not visible: {:?}",
                        items
                            .iter()
                            .filter_map(|item| item.label())
                            .collect::<Vec<_>>()
                    )
                })
                .bounds()
                .center()
        })
    };
    let tail_in_view = |window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let items = snapshots(window);
            let visible_labels = items
                .iter()
                .filter(|item| item.visible())
                .filter_map(|item| item.label());
            assert!(
                !visible_labels
                    .clone()
                    .any(|label| label.contains(synthetic_credential)),
                "expanded output must not expose the synthetic credential"
            );
            items.iter().any(|item| {
                item.visible()
                    && item.label().is_some_and(|label| {
                        label.ends_with(tail)
                            && label.contains("Fixture credential: [credential redacted]")
                    })
                    && window.bounds().contains(&item.bounds().bottom_center())
            })
        })
    };
    let scroll = |window: &mut gpui::VisualTestContext, delta| {
        let position = window.update(|window, _| window.bounds().center());
        window.simulate_event(gpui::ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(delta))),
            ..Default::default()
        });
    };
    let expand = action(window, "Show details for Run Checks");
    window.simulate_click(expand, gpui::Modifiers::default());
    assert!(!tail_in_view(window), "long result must require scrolling");
    scroll(window, -900.0);
    assert!(tail_in_view(window), "scroll reaches the final output line");
    scroll(window, 900.0);
    let collapse = action(window, "Hide details for Run Checks");
    window.simulate_click(collapse, gpui::Modifiers::default());
    action(window, "Show details for Run Checks");
    assert!(!tail_in_view(window), "collapsed result hides its output");
}

#[test]
fn file_tool_card_masks_credential_path_components_and_keeps_safe_parts() {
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
}

#[test]
fn successful_file_tool_cards_do_not_show_line_counts() {
    let read_id = ToolCallId::new();
    let read = ToolCall::new(
        read_id,
        "project.read_file",
        serde_json::json!({"path":"notes/todo.txt"}),
    )
    .expect("valid file tool call");
    let read_result = ToolResult::new(
        read_id,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "PRIVATE_CONTENT_MARKER\nsecond line\nthird line".to_owned(),
            }],
        },
    );
    let details = tool_file_card_details(&read, Some(&read_result))
        .expect("read_file is an allowlisted file tool");
    assert_eq!(details.title, "Read notes/todo.txt");
    assert_eq!(details.preview, None);

    let write_id = ToolCallId::new();
    let write = ToolCall::new(
        write_id,
        "project.write_file",
        serde_json::json!({
            "path":"todo.txt",
            "content":"WRITE_SECRET_MARKER\nsecond line",
            "expected_hash":null
        }),
    )
    .expect("valid file tool call");
    let write_result = ToolResult::new(
        write_id,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "File installed".to_owned(),
            }],
        },
    );
    let details = tool_file_card_details(&write, Some(&write_result))
        .expect("write_file is an allowlisted file tool");
    assert_eq!(details.title, "Wrote todo.txt");
    assert_eq!(details.preview, None);
}

#[test]
fn denied_file_tool_card_names_the_blocked_action_and_shows_the_plain_reason() {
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
}

#[test]
fn file_tool_cards_omit_empty_and_failed_previews_and_reject_parent_paths() {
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

#[test]
fn file_tool_card_path_stays_bounded_without_a_result_preview() {
    let call_id = ToolCallId::new();
    let path = format!("{}.txt", "nested/".repeat(40));
    let call = ToolCall::new(
        call_id,
        "project.read_file",
        serde_json::json!({"path":path}),
    )
    .expect("valid long project-relative path");
    let result = ToolResult::new(
        call_id,
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "line\n".repeat(1_000),
            }],
        },
    );

    let details = tool_file_card_details(&call, Some(&result))
        .expect("read_file is an allowlisted file tool");
    assert!(details.title.ends_with('…'));
    assert!(details.title.chars().count() <= MAX_TOOL_CARD_PATH_CHARS + "Read ".len() + 1);
    assert_eq!(details.preview, None);
}

#[test]
fn transcript_rows_summarize_hook_events_and_hide_file_hashes() {
    let hash = "ab".repeat(32);
    let hook = Message::new(
        MessageId::new(),
        Role::HookNote,
        vec![ContentBlock::Text {
            text: "Hook diagnostic from project hooks.json: PreToolUse hook 'policy gate' failed (exit 1)".to_owned(),
        }],
    );
    assert!(transcript_display_message(&hook).is_some());

    let hook_exit = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::Text {
            text: "Tool error: exit_status: Some(2)\nstdout:\n\nstderr:\nHOOK-BLOCKED-WRITE\n"
                .to_owned(),
        }],
    );
    assert!(transcript_display_message(&hook_exit).is_some());
    assert!(transcript_message_for_display(&hook).is_some());
    assert!(transcript_message_for_display(&hook_exit).is_some());

    let write = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::Text {
            text: format!("installed src/notes.md {hash}"),
        }],
    );
    assert_eq!(
        transcript_display_message(&write),
        Some(("Tool", "Wrote src/notes.md".to_owned()))
    );

    let undo = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::Text {
            text: format!("Restored src/notes.md after undo; SHA-256: {hash}"),
        }],
    );
    let (_, display) = transcript_display_message(&undo).expect("tool message is displayed");
    assert!(display.contains("src/notes.md"));
    assert!(display.contains("[hash hidden]"));
    assert!(!display.contains(&hash));
}

#[test]
fn transcript_shows_invalid_json_hook_diagnostics() {
    let message = Message::new(
        MessageId::new(),
        Role::HookNote,
        vec![ContentBlock::Text {
            text: "Hook diagnostic from project hooks.json: hook process output was not valid JSON"
                .to_owned(),
        }],
    );
    assert!(transcript_message_for_display(&message).is_some());
    assert_eq!(
        transcript_display_message(&message),
        Some(("Hook", "Invalid JSON output".to_owned()))
    );

    let contextual = Message::new(
        MessageId::new(),
        Role::HookNote,
        vec![ContentBlock::Text {
            text: "Hook diagnostic from project hooks.json: UserPromptSubmit hook 'policy prompt' failed (exit 1); hook process output was not valid JSON".to_owned(),
        }],
    );
    assert!(transcript_message_for_display(&contextual).is_some());
    assert_eq!(
        transcript_display_message(&contextual),
        Some(("Hook", "Invalid JSON output".to_owned()))
    );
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
fn send_message_row_says_queued_or_sent_and_never_delivered() {
    let args = serde_json::json!({"to": "Garden lead", "text": "Plant tomatoes"});
    let queued = team_card(
        "send_message",
        args.clone(),
        text_success("Message accepted for delivery to Garden lead (seat s, task t)."),
    );
    assert_eq!(queued.title, "Queued (as last recorded) · Garden lead");
    assert_eq!(
        queued.preview.as_deref(),
        Some("Queued · \"Plant tomatoes\"")
    );
    let named_by_result = team_card(
        "send_message",
        serde_json::json!({"project_id": "p", "seat_id": "s", "text": "Say hi"}),
        text_success("Message accepted for delivery to Greeting Helper (seat s, task t)."),
    );
    assert_eq!(
        named_by_result.title,
        "Queued (as last recorded) · Greeting Helper"
    );
    let delimiter_in_name = team_card(
        "send_message",
        serde_json::json!({"project_id": "p", "seat_id": "s", "text": "Say hi"}),
        text_success(
            "Message accepted for delivery to Helper (seat captain); reviewer (seat s, task t).",
        ),
    );
    assert_eq!(
        delimiter_in_name.title,
        "Queued (as last recorded) · Helper (seat captain); reviewer"
    );
    let sent = team_card(
        "send_message",
        args.clone(),
        text_success("Message sent to Garden lead."),
    );
    assert_eq!(sent.title, "Sent (as last recorded) · Garden lead");
    assert_eq!(sent.preview.as_deref(), Some("Sent · \"Plant tomatoes\""));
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

#[test]
fn list_and_poll_rows_count_what_they_returned_and_mark_partial_pages() {
    let projects = team_card(
        "list_projects",
        serde_json::json!({}),
        text_success(r#"[{"id":"p1","name":"Garden"}]"#),
    );
    assert_eq!(projects.title, "Listed projects");
    assert_eq!(projects.preview.as_deref(), Some("1 project"));
    let seats = team_card(
        "project.list_seats",
        serde_json::json!({}),
        text_success(r#"{"seats":[{"id":"a"},{"id":"b"}],"truncated":true,"next_cursor":"c"}"#),
    );
    assert_eq!(seats.preview.as_deref(), Some("2 seats so far"));
    let work = team_card(
        "project.list_active_work",
        serde_json::json!({}),
        text_success(r#"{"items":[],"has_more":false}"#),
    );
    assert_eq!(work.preview.as_deref(), Some("0 items"));
    for (state, line) in [
        ("running", "Still running"),
        ("completed", "Finished"),
        ("cancelled", "Cancelled"),
    ] {
        let result = team_card(
            "project.read_task_result",
            serde_json::json!({"task_id": "t"}),
            text_success(&format!(r#"{{"run_state":"{state}","result":null}}"#)),
        );
        assert_eq!(result.preview.as_deref(), Some(line));
    }
    let unparsed = team_card(
        "list_projects",
        serde_json::json!({}),
        text_success("not json"),
    );
    assert_eq!(
        unparsed.preview, None,
        "no count is invented from free text"
    );
}

#[test]
fn lead_workflow_rows_read_as_plain_actions_without_the_project_prefix() {
    for (name, title) in [
        ("project.ask_user", "Asked you a question"),
        ("project.set_working_directory", "Set working folder"),
        ("project.complete_work", "Marked work complete"),
    ] {
        let card = team_card(name, serde_json::json!({}), text_success("ok"));
        assert_eq!(card.title, title);
        assert_eq!(card.preview, None);
    }
}
