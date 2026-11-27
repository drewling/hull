use super::*;
use hull_core::{AttemptId, MessageId, RunId, RunState, RunTarget, TaskId, TranscriptCursor};

fn completed_large_message(store: &Store, root: &Path) -> (ProjectId, SeatId, Message) {
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let root = root.canonicalize().unwrap();
    store.create_project(project, "Work", &root).unwrap();
    store
        .create_seat(project, seat, "Builder", "worker")
        .unwrap();
    store.create_task(project, task, "Work", seat).unwrap();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: RunTarget::Project { project, task },
            seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    let expected = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "λ\\\"\n".repeat(250_000),
        }],
    );
    store
        .append_transcript(run, AttemptId::FIRST, &expected)
        .unwrap();
    store
        .finish_run(run, RunState::Completed, seat, None)
        .unwrap();
    (project, seat, expected)
}

#[tokio::test]
async fn cli_transcript_exposes_resumable_unverified_fragments() {
    let directory = TempDir::new().unwrap();
    let artifacts = directory.path().join("artifacts");
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let (project, seat, expected) = completed_large_message(&store, directory.path());
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let mut cursor: Option<TranscriptCursor> = None;
    let mut json = String::new();
    loop {
        let response = cli::execute(
            &runtime,
            project,
            &artifacts,
            &cli::CliCommand::SeatTranscript {
                seat: seat.to_string(),
                cursor,
            },
        )
        .await
        .unwrap();
        assert_eq!(response["complete"], false);
        assert!(response["messages"].as_array().unwrap().is_empty());
        assert!(
            response["fragment_notice"]
                .as_str()
                .unwrap()
                .contains("not messages")
        );
        let fragment = &response["unverified_json_fragments"][0];
        assert_eq!(fragment["message"], expected.id().to_string());
        assert_eq!(
            fragment["offset"].as_u64().unwrap(),
            u64::try_from(json.len()).unwrap()
        );
        json.push_str(fragment["json"].as_str().unwrap());
        cursor = serde_json::from_value(response["next_cursor"].clone()).unwrap();
        if fragment["final_fragment"] == true {
            assert!(cursor.is_none());
            break;
        }
        assert!(cursor.is_some());
    }
    assert_eq!(serde_json::from_str::<Message>(&json).unwrap(), expected);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

const HOOK_WARNINGS: [&str; 4] = [
    "Hook diagnostic from project hooks.json: hook configuration is not valid JSON",
    "Hook diagnostic from project hooks.json: hook configuration is not valid JSON",
    "Hook diagnostic from project hooks.json: hook configuration must contain a hooks object",
    "Hook diagnostic from project hooks.json: hook configuration is not valid JSON",
];

fn completed_hook_warnings(store: &Store, root: &Path) -> (ProjectId, SeatId) {
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let root = root.canonicalize().unwrap();
    store.create_project(project, "Work", &root).unwrap();
    store
        .create_seat(project, seat, "Builder", "worker")
        .unwrap();
    store.create_task(project, task, "Work", seat).unwrap();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: RunTarget::Project { project, task },
            seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    for warning in HOOK_WARNINGS {
        store
            .append_transcript(
                run,
                AttemptId::FIRST,
                &Message::new(
                    MessageId::new(),
                    Role::HookNote,
                    vec![ContentBlock::Text {
                        text: warning.into(),
                    }],
                ),
            )
            .unwrap();
    }
    store
        .finish_run(run, RunState::Completed, seat, None)
        .unwrap();
    (project, seat)
}

#[tokio::test]
async fn cli_transcript_preserves_recorded_hook_warning_transitions() {
    let directory = TempDir::new().unwrap();
    let artifacts = directory.path().join("artifacts");
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let (project, seat) = completed_hook_warnings(&store, directory.path());
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let response = cli::execute(
        &runtime,
        project,
        &artifacts,
        &cli::CliCommand::SeatTranscript {
            seat: seat.to_string(),
            cursor: None,
        },
    )
    .await
    .unwrap();
    let blocks: Vec<hull_runtime::TranscriptMessageBlock> =
        serde_json::from_value(response["messages"].clone()).unwrap();
    let texts: Vec<_> = blocks
        .iter()
        .flat_map(|block| block.message.content())
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, HOOK_WARNINGS);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
