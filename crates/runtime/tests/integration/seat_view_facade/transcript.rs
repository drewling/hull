use super::*;

fn pending_wakes(store: &Store, project: ProjectId) -> Vec<hull_core::WakeIntent> {
    store
        .pending_wakes_due(
            project,
            hull_core::Timestamp::from_utc(jiff::Timestamp::MAX).unwrap(),
            10_000,
        )
        .unwrap()
}

struct TranscriptFixture {
    directory: TempDir,
    database: std::path::PathBuf,
    project: ProjectId,
    run: RunId,
    store: Store,
}

fn transcript_fixture(title: &str) -> TranscriptFixture {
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
    store.create_task(project, task, title, seat).unwrap();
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
    TranscriptFixture {
        directory,
        database,
        project,
        run,
        store,
    }
}

fn mixed_transcript_message() -> Message {
    Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![
            ContentBlock::Text {
                text: "é\\\"\n".repeat(300_000),
            },
            ContentBlock::ToolCall(
                hull_core::ToolCall::new(
                    hull_core::ToolCallId::new(),
                    "sample",
                    serde_json::json!({"mixed": "ø\\\"\n"}),
                )
                .unwrap(),
            ),
            ContentBlock::Image {
                artifact: hull_core::ArtifactRef {
                    path: hull_core::ProjectRelativePath::new("images/test.png").unwrap(),
                    content_hash: hull_core::ContentHash::sha256(b"image"),
                    media_type: Some("image/png".into()),
                    integrity_commitment: None,
                },
            },
            ContentBlock::ToolResult(hull_core::ToolResult::new(
                hull_core::ToolCallId::new(),
                hull_core::ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: "nested λ".into(),
                    }],
                },
            )),
        ],
    )
}

async fn check_fragment_scope_and_append(
    runtime: &Runtime,
    store: &Store,
    project: ProjectId,
    run: RunId,
    continuation: hull_core::TranscriptCursor,
) {
    let mut invalid = continuation.fragment().unwrap();
    invalid.message = MessageId::new();
    assert!(matches!(
        runtime
            .transcript_page(
                Some(project),
                run,
                Some(continuation.with_fragment(invalid)),
                1,
                65_536
            )
            .await,
        Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::InvalidContinuationCursor
    ));
    assert!(
        runtime
            .transcript_page(Some(ProjectId::new()), run, Some(continuation), 1, 65_536)
            .await
            .is_err()
    );
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            &Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "newer".into(),
                }],
            ),
        )
        .unwrap();
}

#[tokio::test]
async fn oversized_transcript_message_has_a_continuation_instead_of_failing_the_page() {
    let fixture = transcript_fixture("Large transcript");
    let TranscriptFixture {
        store,
        project,
        run,
        directory,
        ..
    } = fixture;
    let runtime = Runtime::new(
        store.clone(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let expected = mixed_transcript_message();
    store
        .append_transcript(run, AttemptId::FIRST, &expected)
        .unwrap();
    assert!(matches!(
        runtime
            .transcript_page(Some(project), run, None, 1, 1047)
            .await,
        Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::LimitExceeded
    ));
    let tiny = runtime
        .transcript_page(Some(project), run, None, 1, 1048)
        .await
        .unwrap();
    assert!(serde_json::to_vec(&tiny).unwrap().len() <= 1048);
    assert!(tiny.fragment.is_some() && tiny.next_cursor.is_some());
    let mut cursor = None;
    let mut json = String::new();
    let mut appended = false;
    loop {
        let page = runtime
            .transcript_page(Some(project), run, cursor, 1, 65_536)
            .await
            .expect("an oversized message must be continuable, not make the page unavailable");
        assert!(serde_json::to_vec(&page).unwrap().len() <= 65_536);
        assert!(page.records.is_empty());
        let fragment = page
            .fragment
            .expect("oversized message yields unverified JSON");
        assert_eq!(fragment.message, expected.id());
        assert_eq!(fragment.offset, u64::try_from(json.len()).unwrap());
        json.push_str(&fragment.json);
        cursor = page.next_cursor;
        if !appended {
            let continuation = cursor.expect("the first fragment has a continuation");
            check_fragment_scope_and_append(&runtime, &store, project, run, continuation).await;
            appended = true;
        }
        assert_eq!(page.high_water_sequence, Some(0));
        if fragment.final_fragment {
            assert!(cursor.is_none());
            break;
        }
        assert!(cursor.is_some());
    }
    assert_eq!(serde_json::from_str::<Message>(&json).unwrap(), expected);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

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
    let fixture = transcript_fixture("Corrupt transcript");
    let TranscriptFixture {
        store,
        project,
        run,
        database,
        directory,
    } = fixture;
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

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "This exercises coherent transcript paging, reopen, and no-wake behavior through the public Runtime and SQLite Store."
)]
async fn runtime_transcript_page_freezes_high_water_and_reopens_without_waking() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite");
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
        .create_task(project, task, "Transcript page facade", seat)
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
            .append_transcript(run, attempt, &message(sequence))
            .unwrap();
    }
    let wakes_before_read = pending_wakes(&store, project);
    let first = runtime
        .transcript_page(Some(project), run, None, 1, 4096)
        .await
        .unwrap();
    assert_eq!(first.high_water_sequence, Some(1));
    assert!(serde_json::to_vec(&first).unwrap().len() <= 4096);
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
    store.append_transcript(run, attempt, &message(2)).unwrap();

    let second = runtime
        .transcript_page(Some(project), run, Some(continuation), 1, 4096)
        .await
        .unwrap();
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
    assert_eq!(pending_wakes(&store, project), wakes_before_read);
    let fresh = runtime
        .transcript_page(Some(project), run, None, 10, 4096)
        .await
        .unwrap();
    assert_eq!(
        fresh
            .records
            .iter()
            .map(|record| record.sequence)
            .collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert!(fresh.next_cursor.is_none());
    assert!(matches!(
        runtime
            .transcript_page(Some(ProjectId::new()), run, None, 1, 4096)
            .await,
        Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::ProjectNotFound
    ));
    store
        .finish_run(run, hull_core::RunState::Completed, seat, None)
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store);

    let reopened = Runtime::open_local(directory.path()).await.unwrap();
    let after_reopen = reopened
        .transcript_page(Some(project), run, Some(continuation), 1, 4096)
        .await
        .unwrap();
    assert_eq!(after_reopen, second);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
