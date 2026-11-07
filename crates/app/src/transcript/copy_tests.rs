use super::{
    TranscriptCopyTarget, TranscriptMessageBlock, TranscriptMessageKey, TranscriptRow,
    TranscriptRowKind, TranscriptView,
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
fn user_message_and_code_copy_keep_the_latest_feedback(test_cx: &mut gpui::TestAppContext) {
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
    let run = RunId::new();
    let key = TranscriptMessageKey::Block { run, sequence: 1 };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let mut view = TranscriptView::new(data, target, seat, window, cx);
        view.error = None;
        view.run = Some(run);
        view.rows = vec![TranscriptRow {
            run,
            kind: TranscriptRowKind::Block(TranscriptMessageBlock {
                sequence: 1,
                artifact: ArtifactRef {
                    path: ProjectRelativePath::new("test/message.json").unwrap(),
                    content_hash: ContentHash::sha256(body.as_bytes()),
                    media_type: None,
                },
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text { text: body.into() }],
                ),
                committed_at: None,
            }),
        }];
        view.list.reset(view.rows.len());
        view
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let message_id: &'static str =
        Box::leak(format!("transcript-message-copy-{}", key.suffix()).into_boxed_str());
    let message = window
        .debug_bounds(message_id)
        .expect("message copy remains mounted for activation");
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
}
