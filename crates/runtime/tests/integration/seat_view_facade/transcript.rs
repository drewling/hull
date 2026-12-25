use super::*;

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
    let path = directory.path().canonicalize().unwrap();
    let message = Message::from_text(Role::Assistant, "x".repeat(70_000)).with_path_context(
        hull_core::MessagePathContext {
            folders: hull_core::ProjectFolders::new(path.clone(), Vec::new()),
            working_directory: path,
        },
    );
    store
        .append_transcript(run, AttemptId::FIRST, &message)
        .unwrap();
    let mut cursor = None;
    let mut serialized = String::new();
    loop {
        let page = store
            .transcript_page(Some(project), run, cursor, 1, 4096)
            .unwrap();
        let fragment = page.fragment.unwrap();
        serialized.push_str(&fragment.json);
        cursor = page.next_cursor;
        if fragment.final_fragment {
            break;
        }
    }
    let restored: Message = serde_json::from_str(&serialized).unwrap();
    assert_eq!(restored, message);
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
            .transcript_page(Some(project), run, cursor, 1, 4096)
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
