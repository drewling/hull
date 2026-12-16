use crate::{Runtime, RuntimeError, RuntimeStoreErrorKind, ShutdownMode};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, SeatId, TaskId,
};
use tempfile::TempDir;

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
                    &Message::from_text(Role::User, "newer"),
                )
                .map(|_| ())
        })
        .await
        .unwrap();
}

async fn open_transcript_fixture(
    directory: &TempDir,
    messages: Vec<Message>,
) -> (Runtime, ProjectId, SeatId, RunId) {
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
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
    runtime
        .store_call(move |store| {
            store.begin_run(&hull_store::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "route".into(),
                model: "model".into(),
            })?;
            for message in messages {
                store.append_transcript(run, AttemptId::FIRST, &message)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    (runtime, project, seat, run)
}

#[tokio::test]
async fn oversized_transcript_message_has_a_continuation_instead_of_failing_the_page() {
    let directory = TempDir::new().unwrap();
    let expected = mixed_transcript_message();
    let (runtime, project, _, run) =
        open_transcript_fixture(&directory, vec![expected.clone()]).await;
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
        assert!(page.blocks.is_empty());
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
