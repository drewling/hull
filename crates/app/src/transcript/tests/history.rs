use crate::{runtime_data::RuntimeHost, seat_view::SeatViewTarget};
use hull_core::{AttemptId, ContentBlock, Message, MessageId, Role, RunId, RunTarget, SeatId};
use hull_runtime::{NewRun, Store};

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
