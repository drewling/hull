use super::*;
use crate::{
    AttemptState, CommandId, ContentHash, CreateTaskWithInput, ProjectRelativePath, RunContext,
    RunState, Scope, SourceRevision,
};
use hull_core::{ContentBlock, Message, MessageId, Role};
use tempfile::TempDir;

struct SourceFixture {
    _directory: TempDir,
    store: Store,
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    attempt: AttemptId,
    input: ArtifactRef,
    messages: Vec<Message>,
}

struct SourceFixtureBase {
    _directory: TempDir,
    store: Store,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    input: ArtifactRef,
}

fn source_fixture_base() -> SourceFixtureBase {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("store.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Manual compaction",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();

    let input = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .unwrap(),
        content_hash: ContentHash::sha256(b"the authored chat prompt"),
        media_type: Some("application/json".to_owned()),
    };
    store
        .create_task_with_input(CreateTaskWithInput {
            command_id: CommandId::new(),
            project,
            task,
            title: "Queue-less chat".to_owned(),
            queue_item: None,
            owner: seat,
            input: input.clone(),
        })
        .unwrap();

    SourceFixtureBase {
        _directory: directory,
        store,
        project,
        seat,
        task,
        input,
    }
}

fn source_fixture(completed: bool) -> SourceFixture {
    let SourceFixtureBase {
        _directory: directory,
        store,
        project,
        seat,
        task,
        input,
    } = source_fixture_base();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"instructions"),
    );
    let run = RunId::new();
    store
        .begin_run(RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![source_revision.clone()],
        ))
        .unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".to_owned(),
                route: "fixture-route".to_owned(),
                model: "fixture-model".to_owned(),
                source_revision,
                credential_ref: None,
            },
            None,
        )
        .unwrap();

    let messages = vec![
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Please explain the change.".to_owned(),
            }],
        ),
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "The change updates the queue-less chat.".to_owned(),
            }],
        ),
    ];
    for message in &messages {
        store
            .append_transcript(run, attempt, message.clone())
            .unwrap();
    }

    if completed {
        store
            .transition_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptState::Completed,
                seat,
            )
            .unwrap();
        store
            .transition_run(CommandId::new(), run, RunState::Completed, seat)
            .unwrap();
    }

    SourceFixture {
        _directory: directory,
        store,
        project,
        seat,
        run,
        attempt,
        input,
        messages,
    }
}

#[test]
fn chat_history_returns_input_and_messages_until_context_is_cleared() {
    let fixture = source_fixture(true);
    let history = fixture
        .store
        .completed_chat_history(fixture.project, fixture.seat, None)
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].0.as_ref(), Some(&fixture.input));
    let messages = history[0]
        .1
        .iter()
        .map(|record| &record.message)
        .collect::<Vec<_>>();
    assert_eq!(messages, fixture.messages.iter().collect::<Vec<_>>());

    fixture
        .store
        .clear_transcript_context(fixture.project, fixture.seat)
        .unwrap();
    let cleared = fixture
        .store
        .completed_chat_history(fixture.project, fixture.seat, None)
        .unwrap();
    assert!(
        cleared
            .iter()
            .all(|(input, records)| input.is_none() && records.is_empty())
    );
    assert!(
        fixture
            .store
            .context_transcripts(fixture.seat, fixture.run)
            .unwrap()
            .is_empty()
    );

    let (run, attempt, _) = fixture
        .store
        .manual_compaction_target(fixture.project, fixture.seat)
        .unwrap();
    assert_eq!((run, attempt), (fixture.run, fixture.attempt));
}

#[test]
fn clearing_or_compacting_waits_for_an_active_run() {
    let fixture = source_fixture(false);
    assert!(matches!(
        fixture
            .store
            .manual_compaction_target(fixture.project, fixture.seat),
        Err(StoreError::InvalidTransition)
    ));
    assert!(matches!(
        fixture
            .store
            .clear_transcript_context(fixture.project, fixture.seat),
        Err(StoreError::InvalidTransition)
    ));
}
