use super::*;
use crate::{runtime_data::RuntimeProjectData, seat_view::SeatViewTarget};
use hull_core::{CommandId, ProjectId, RunTarget, SeatId};
use hull_runtime::{NewRun, Runtime, RuntimeCommand, Store};

#[gpui::test]
async fn hull_lead_history_shows_project_free_transcript(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("history.sqlite")).unwrap();
    let run = RunId::new();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "Host response".into(),
                }],
            ),
        )
        .unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let project = ProjectId::new();
    let seat_id = SeatId::new();
    for command in [
        RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Test".into(),
            root: root.path().to_owned(),
        },
        RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: seat_id,
            name: "Test".into(),
            role: "lead".into(),
        },
    ] {
        executor.block_on(runtime.submit(command)).unwrap();
    }
    let mut seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .remove(0);
    seat.seat = SeatId::HULL_LEAD;
    let target = SeatViewTarget {
        project,
        seat: SeatId::HULL_LEAD,
    };
    let data = RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Test");
    let (view, window) = test_cx
        .add_window_view(move |window, cx| TranscriptView::new(data, target, &seat, window, cx));
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        std::time::Duration::from_secs(5),
        |view, _| {
            if !view.rows.is_empty() || view.error.is_some() {
                Ok(())
            } else {
                Err("transcript history is still loading".into())
            }
        },
    )
    .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.error.is_none(), "history load failed: {:?}", view.error);
        assert!(view.rows.iter().any(|row| matches!(&row.kind, TranscriptRowKind::Block(block)
            if block.message.content().iter().any(|content| matches!(content, ContentBlock::Text { text } if text == "Host response")))));
    });
}
