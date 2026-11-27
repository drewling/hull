use crate::{Runtime, RuntimeError, RuntimeStoreErrorKind, ShutdownMode};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, SeatId, TaskId,
};
use tempfile::TempDir;

async fn pending_wakes(runtime: &Runtime, project: ProjectId) -> Vec<hull_core::WakeIntent> {
    runtime
        .pending_wakes_due(
            project,
            hull_core::Timestamp::from_utc(jiff::Timestamp::MAX).unwrap(),
            10_000,
        )
        .await
        .unwrap()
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
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == RuntimeStoreErrorKind::InvalidContinuationCursor
    ));
    assert!(
        runtime
            .transcript_page(Some(ProjectId::new()), run, Some(continuation), 1, 65_536)
            .await
            .is_err()
    );
    runtime
        .store_call(move |store| {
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
                .map(|_| ())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn oversized_transcript_message_has_a_continuation_instead_of_failing_the_page() {
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let expected = mixed_transcript_message();
    let initial = expected.clone();
    let root = directory.path().canonicalize().unwrap();
    runtime
        .store_call(move |store| {
            store.create_project(project, "Seat view acceptance", &root)?;
            store.create_seat(project, seat, "Builder", "implementer")?;
            store.create_task(project, task, "Large transcript", seat)?;
            store.begin_run(&hull_store::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "route".into(),
                model: "model".into(),
            })?;
            store.append_transcript(run, AttemptId::FIRST, &initial)?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(matches!(
        runtime
            .transcript_page(Some(project), run, None, 1, 1047)
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == RuntimeStoreErrorKind::LimitExceeded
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
            check_fragment_scope_and_append(&runtime, project, run, continuation).await;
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
#[expect(
    clippy::too_many_lines,
    reason = "This exercises coherent transcript paging, reopen, and no-wake behavior through the public Runtime and SQLite Store."
)]
async fn runtime_transcript_page_freezes_high_water_and_reopens_without_waking() {
    let directory = TempDir::new().unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    runtime
        .create_project(
            project,
            "Seat view acceptance".into(),
            directory.path().into(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Builder".into(), "implementer".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Transcript page facade".into(), seat)
        .await
        .unwrap();
    let attempt = AttemptId::FIRST;
    let message = |sequence| {
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: format!("transcript message {sequence}"),
            }],
        )
    };
    runtime
        .store_call(move |store| {
            store.begin_run(&hull_store::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "route".to_owned(),
                model: "model".to_owned(),
            })?;
            for sequence in 0..2 {
                store.append_transcript(run, attempt, &message(sequence))?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let wakes_before_read = pending_wakes(&runtime, project).await;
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
    runtime
        .store_call(move |store| store.append_transcript(run, attempt, &message(2)))
        .await
        .unwrap();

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
    assert_eq!(pending_wakes(&runtime, project).await, wakes_before_read);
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
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == RuntimeStoreErrorKind::ProjectNotFound
    ));
    runtime
        .store_call(move |store| store.finish_run(run, hull_core::RunState::Completed, seat, None))
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = Runtime::open_local(directory.path()).await.unwrap();
    let after_reopen = reopened
        .transcript_page(Some(project), run, Some(continuation), 1, 4096)
        .await
        .unwrap();
    assert_eq!(after_reopen, second);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
