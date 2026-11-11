use crate::{runtime_data::RuntimeHost, seat_view::SeatViewTarget};
use hull_core::{
    AttemptId, CommandId, ContentBlock, Message, MessageId, Role, RunId, RunState, RunTarget,
    SeatId,
};
use hull_runtime::{NewRun, Store};

fn write_host_turn(store: &Store, run: RunId, prompt: &str, reply: &str) {
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    for (role, text) in [(Role::User, prompt), (Role::Assistant, reply)] {
        store
            .append_transcript(
                run,
                AttemptId::FIRST,
                Message::new(
                    MessageId::new(),
                    role,
                    vec![ContentBlock::Text { text: text.into() }],
                ),
            )
            .unwrap();
    }
    store
        .finish_run(
            CommandId::new(),
            run,
            RunState::Completed,
            SeatId::HULL_LEAD,
            None,
        )
        .unwrap();
}

fn wait_for_rows(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::TranscriptView>,
    count: usize,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        window.run_until_parked();
        if window.update(|_, cx| view.read(cx).rows.len() == count) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "transcript rows did not load"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[gpui::test]
fn consecutive_host_turns_stay_chronological_after_admission(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let first = RunId::new();
    let second = RunId::new();
    write_host_turn(&store, first, "First question", "First answer");
    let host = RuntimeHost::start_at(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx
        .add_window_view(move |_, cx| super::TranscriptView::new(data, target, "Hull".into(), cx));
    wait_for_rows(window, &view, 2);
    write_host_turn(&store, second, "Second question", "Second answer");
    let (_provisional_sender, provisional) = tokio::sync::broadcast::channel(8);
    let (_completion_sender, completion) = tokio::sync::oneshot::channel();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.attach_started_run(
                crate::runtime_data::StartedRun {
                    project: None,
                    task: None,
                    owner: SeatId::HULL_LEAD,
                    run: second,
                    attempt: AttemptId::FIRST,
                    tool_activity: None,
                    provisional,
                    completion,
                },
                None,
                cx,
            )
        })
    });
    wait_for_rows(window, &view, 4);
    window.update(|_, cx| {
        let view = view.read(cx);
        let rows = view
            .rows
            .iter()
            .map(|row| (row.run, super::message_text(row.message())))
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            vec![
                (first, "First question".into()),
                (first, "First answer".into()),
                (second, "Second question".into()),
                (second, "Second answer".into())
            ]
        );
    });
}

#[test]
fn hull_lead_history_shows_project_free_transcript() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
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
    drop(store);
    let host = RuntimeHost::start_at(root.path().to_owned()).unwrap();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let data = host.data();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor.block_on(async {
        assert!(data.load_projects(0, 10).await.unwrap().projects.is_empty());
        let runs = data.load_seat_transcript_runs(target).await.unwrap();
        assert!(
            runs.iter()
                .any(|entry| entry.run == run && entry.task.is_none())
        );
        let page = data
            .load_transcript_content_page(target, run, None)
            .await
            .unwrap();
        assert_eq!(page.project, None);
        assert!(page.blocks.iter().any(|block| {
            block.message.content().iter().any(
                |content| matches!(content, ContentBlock::Text { text } if text == "Host response"),
            )
        }));
    });
}
