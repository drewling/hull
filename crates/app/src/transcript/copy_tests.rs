use super::{
    TranscriptCopyTarget, TranscriptMessageBlock, TranscriptMessageKey, TranscriptRow,
    TranscriptRowKind, TranscriptView,
};
use crate::{runtime_data::RuntimeProjectData, seat_view::SeatViewTarget};
use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, SeatId, ToolCallId, ToolOutcome,
    ToolResult,
};
use hull_runtime::open_project_free_host_runtime;
use std::time::Duration;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises both rendered copy actions and their feedback lifetime."
)]
fn message_and_code_copy_keep_the_latest_feedback(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let directory = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat_id = SeatId::new();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let environment = executor.block_on(crate::runtime_data::test_support::test_shell_environment(
        directory.path(),
    ));
    let runtime = executor
        .block_on(open_project_free_host_runtime(
            directory.path(),
            environment,
        ))
        .unwrap()
        .runtime;
    executor
        .block_on(runtime.create_project(project, "Copy test".into(), std::env::temp_dir()))
        .unwrap();
    executor
        .block_on(runtime.create_seat(project, seat_id, "Builder".into(), "implementer".into()))
        .unwrap();
    let seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .into_iter()
        .find(|seat| seat.seat == seat_id)
        .unwrap();
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Copy test");
    // A mismatched target prevents unrelated asynchronous transcript loads in this UI fixture.
    let target = SeatViewTarget {
        project: Some(ProjectId::new()),
        seat: seat_id,
    };
    let body = "Before\n```rust\nlet value = 42;\n```\nAfter";
    let clock = test_cx.executor();
    let run = RunId::new();
    let key = TranscriptMessageKey::Block { run, sequence: 1 };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let mut view = TranscriptView::new(
            data.host_data(),
            target,
            seat.display_name.clone(),
            Some(&seat),
            window,
            cx,
        );
        view.error = None;
        view.run = Some(run);
        view.edit_rows(|rows| {
            *rows = vec![TranscriptRow {
                run,
                kind: TranscriptRowKind::Block(TranscriptMessageBlock {
                    sequence: 1,
                    message: Message::new(
                        MessageId::new(),
                        Role::Assistant,
                        vec![ContentBlock::Text { text: body.into() }],
                    ),
                    committed_at: None,
                }),
            }]
        });
        view.list.reset(view.rows.len());
        view
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.starts_with("Copy message ")
                        && label.ends_with(" from Builder")))
        );
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Copy code block 1 from Builder"))
        );
    });
    let message_id: &'static str =
        Box::leak(format!("transcript-message-copy-{}", key.suffix()).into_boxed_str());
    let message = window
        .debug_bounds(message_id)
        .expect("message copy is visible");
    window.simulate_click(message.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(body)
        );
        assert_eq!(
            view.read(cx).copied_target,
            Some(TranscriptCopyTarget::Message(key))
        );
    });
    clock.advance_clock(Duration::from_millis(1000));
    let code_id: &'static str =
        Box::leak(format!("transcript-code-copy-{}-0", key.suffix()).into_boxed_str());
    let code = window.debug_bounds(code_id).expect("code copy is visible");
    window.simulate_click(code.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("let value = 42;")
        );
        assert_eq!(
            view.read(cx).copied_target,
            Some(TranscriptCopyTarget::Code {
                message: key,
                index: 0
            })
        );
    });
    clock.advance_clock(Duration::from_millis(600));
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).copied_target,
            Some(TranscriptCopyTarget::Code {
                message: key,
                index: 0
            })
        );
    });
    clock.advance_clock(Duration::from_millis(1000));
    window.update(|_, cx| assert_eq!(view.read(cx).copied_target, None));

    let tool_key = TranscriptMessageKey::Block { run, sequence: 2 };
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.edit_rows(|rows| *rows = vec![TranscriptRow {
                run,
                kind: TranscriptRowKind::Block(TranscriptMessageBlock {
                    sequence: 2,
                    message: Message::new(
                        MessageId::new(),
                        Role::Tool,
                        vec![ContentBlock::ToolResult(ToolResult::new(
                            ToolCallId::new(),
                            ToolOutcome::Success {
                                content: vec![ContentBlock::Text {
                                    text: "Before\nOPENAI_API_KEY=fixture-value-123\nFound at (https://output.example/private?search=fixture-query). After".into(),
                                }],
                            },
                        ))],
                    ),
                    committed_at: None,
                }),
            }]);
            view.list.reset(view.rows.len());
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let tool_copy_id: &'static str =
        Box::leak(format!("transcript-message-copy-{}", tool_key.suffix()).into_boxed_str());
    let bounds = window
        .debug_bounds(tool_copy_id)
        .expect("tool message copy is visible");
    window.simulate_click(bounds.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        let copy = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("copied text");
        assert!(copy.contains("Before") && copy.contains("After"));
        assert!(
            copy.contains("Found at ([URL redacted]). After"),
            "tool copy should redact URLs and preserve surrounding text"
        );
        assert!(!copy.contains("output.example") && !copy.contains("fixture-query"));
        assert!(copy.contains("[credential redacted]"));
        assert!(!copy.contains("fixture-value-123"));
    });
}
