use super::{
    TranscriptCopyTarget, TranscriptMessageBlock, TranscriptPageLoadState, TranscriptView,
};
use crate::{seat_view::SeatViewTarget, shell::runtime_data::RuntimeProjectData};
use hull_core::{
    ArtifactRef, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, Role, RunId, SeatId,
};
use hull_runtime::{Runtime, RuntimeCommand, Store};
use std::time::Duration;

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises both rendered copy actions and their feedback lifetime."
)]
fn message_and_code_copy_keep_the_latest_feedback(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let directory = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat_id = SeatId::new();
    let store = Store::open(directory.path().join("copy.sqlite")).unwrap();
    let runtime = Runtime::new(store, directory.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Copy test".into(),
            root: None,
        }))
        .unwrap();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: seat_id,
            name: "Builder".into(),
            role: "implementer".into(),
        }))
        .unwrap();
    let seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .into_iter()
        .next()
        .unwrap();
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Copy test");
    // A mismatched target prevents unrelated asynchronous transcript loads in this UI fixture.
    let target = SeatViewTarget {
        project: ProjectId::new(),
        seat: seat_id,
        epoch: 1,
    };
    let body = "Before\n```rust\nlet value = 42;\n```\nAfter";
    let clock = test_cx.executor();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let focus = cx.focus_handle().tab_stop(true);
        let mut view = TranscriptView::new(data, target, seat, focus, window, cx);
        view.error = None;
        view.run = Some(RunId::new());
        view.page_load_state = TranscriptPageLoadState::Loaded;
        view.blocks = vec![TranscriptMessageBlock {
            sequence: 1,
            artifact: ArtifactRef {
                path: ProjectRelativePath::new("test/message.json").unwrap(),
                content_hash: ContentHash::sha256(body.as_bytes()),
                media_type: None,
            },
            message: Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text { text: body.into() }],
            ),
        }];
        view.list.reset(1);
        view
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let message = window
        .debug_bounds("transcript-message-copy-1")
        .expect("message copy is visible");
    window.simulate_click(message.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(body)
        );
        assert_eq!(
            view.read(cx).copied_target,
            Some(TranscriptCopyTarget::Message(1))
        );
    });
    clock.advance_clock(Duration::from_millis(1000));
    let code = window
        .debug_bounds("transcript-code-copy-1-0")
        .expect("code copy is visible");
    window.simulate_click(code.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("let value = 42;")
        );
        assert_eq!(
            view.read(cx).copied_target,
            Some(TranscriptCopyTarget::Code {
                sequence: 1,
                index: 0
            })
        );
    });
    clock.advance_clock(Duration::from_millis(600));
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).copied_target,
            Some(TranscriptCopyTarget::Code {
                sequence: 1,
                index: 0
            })
        );
    });
    clock.advance_clock(Duration::from_millis(1000));
    window.update(|_, cx| assert_eq!(view.read(cx).copied_target, None));
}
