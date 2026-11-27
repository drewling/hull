use super::*;

#[tokio::test]
async fn complete_record_page_includes_framing_in_its_serialized_budget() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    store
        .create_project(
            project,
            "Seat view acceptance",
            &directory.path().canonicalize().unwrap(),
        )
        .unwrap();
    store
        .create_seat(project, seat, "Builder", "implementer")
        .unwrap();
    store.create_task(project, task, "Budget", seat).unwrap();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    for _ in 0..8 {
        store
            .append_transcript(
                run,
                AttemptId::FIRST,
                &Message::new(
                    MessageId::new(),
                    Role::Assistant,
                    vec![ContentBlock::Text {
                        text: "x".repeat(600),
                    }],
                ),
            )
            .unwrap();
    }
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let page = runtime
        .transcript_page(Some(project), run, None, 100, 4096)
        .await
        .unwrap();
    assert!(page.records.len() > 1);
    assert!(page.fragment.is_none() && page.next_cursor.is_some());
    assert!(serde_json::to_vec(&page).unwrap().len() <= 4096);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn corrupt_oversized_json_is_only_returned_as_unverified_fragments() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    store
        .create_project(
            project,
            "Seat view acceptance",
            &directory.path().canonicalize().unwrap(),
        )
        .unwrap();
    store
        .create_seat(project, seat, "Builder", "implementer")
        .unwrap();
    let task = TaskId::new();
    store
        .create_task(project, task, "Corrupt transcript", seat)
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            &Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "initial".into(),
                }],
            ),
        )
        .unwrap();
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE transcripts SET message_json=?1 WHERE run_id=?2",
            rusqlite::params![
                format!("{{\"broken\":\"{}", "x".repeat(70_000)),
                run.to_string()
            ],
        )
        .unwrap();
    drop(connection);
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let mut cursor = None;
    let mut json = String::new();
    loop {
        let page = runtime
            .transcript_content_page(Some(project), run, cursor, 1, 4096)
            .await
            .unwrap();
        assert!(page.blocks.is_empty());
        let fragment = page
            .fragment
            .expect("corrupt JSON is explicitly unverified");
        json.push_str(&fragment.json);
        cursor = page.next_cursor;
        if fragment.final_fragment {
            break;
        }
    }
    assert!(serde_json::from_str::<Message>(&json).is_err());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
