use super::*;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This exercises coherent transcript paging, reopen, and no-wake behavior through the public Runtime and SQLite Store."
)]
async fn runtime_transcript_page_freezes_high_water_and_reopens_without_waking() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    let runtime = Runtime::new(
        store.clone(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    create_project_and_seat(&runtime, project, seat).await;
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Transcript page facade",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let run = RunId::new();
    let attempt = AttemptId::FIRST;
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    let runs = runtime
        .seat_transcript_runs(Some(project), seat)
        .await
        .unwrap();
    assert_eq!(runs[0].state, Some(hull_core::RunState::Running));
    let message = |sequence| {
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: format!("transcript message {sequence}"),
            }],
        )
    };
    for sequence in 0..2 {
        store
            .append_transcript(run, attempt, message(sequence))
            .unwrap();
    }
    let events_before_read = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    let first = runtime
        .transcript_page(Some(project), run, None, 1, 4096)
        .await
        .unwrap();
    assert_eq!(first.high_water_sequence, Some(1));
    assert!(
        first
            .records
            .first()
            .is_some_and(|record| record.committed_at.is_some())
    );
    assert_eq!(
        first
            .records
            .iter()
            .map(|record| record.sequence)
            .collect::<Vec<_>>(),
        vec![0]
    );
    let continuation = first
        .next_cursor
        .expect("second committed record has a next page");
    let content_first = runtime
        .transcript_content_page(Some(project), run, None, 1, 4096)
        .await
        .unwrap();
    assert_eq!(content_first.blocks.len(), 1);
    assert_eq!(content_first.blocks[0].sequence, 0);
    assert_eq!(
        content_first.blocks[0].committed_at,
        first.records[0].committed_at
    );
    assert!(matches!(
        content_first.blocks[0].message.content(),
        [ContentBlock::Text { text }] if text == "transcript message 0"
    ));
    store.append_transcript(run, attempt, message(2)).unwrap();

    let second = runtime
        .transcript_page(Some(project), run, Some(continuation), 1, 4096)
        .await
        .unwrap();
    assert_eq!(second.snapshot_cursor, first.snapshot_cursor);
    assert_eq!(second.high_water_sequence, Some(1));
    assert_eq!(
        second
            .records
            .iter()
            .map(|record| record.sequence)
            .collect::<Vec<_>>(),
        vec![1]
    );
    assert!(second.next_cursor.is_none());
    let content_second = runtime
        .transcript_content_page(Some(project), run, content_first.next_cursor, 1, 4096)
        .await
        .unwrap();
    assert_eq!(content_second.high_water_sequence, Some(1));
    assert_eq!(content_second.blocks[0].sequence, 1);
    assert!(content_second.next_cursor.is_none());
    let events_after_read = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert_eq!(
        events_after_read.events.len(),
        events_before_read.events.len() + 1
    );
    assert!(matches!(
        runtime
            .transcript_page(Some(ProjectId::new()), run, None, 1, 4096)
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::ProjectNotFound
        ))
    ));
    store
        .finish_run(
            CommandId::new(),
            run,
            hull_core::RunState::Failed,
            seat,
            None,
        )
        .unwrap();
    let runs = runtime
        .seat_transcript_runs(Some(project), seat)
        .await
        .unwrap();
    assert_eq!(runs[0].state, Some(hull_core::RunState::Failed));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store);

    let reopened = make_runtime(&directory, &database);
    let runs = reopened
        .seat_transcript_runs(Some(project), seat)
        .await
        .unwrap();
    assert_eq!(runs[0].state, Some(hull_core::RunState::Failed));
    let after_reopen = reopened
        .transcript_page(Some(project), run, Some(continuation), 1, 4096)
        .await
        .unwrap();
    assert_eq!(after_reopen, second);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
