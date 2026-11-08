use super::*;
use crate::{
    AttemptState, CommandId, ContentHash, CreateTaskWithInput, HumanControlLease,
    ProjectRelativePath, RunContext, RunState, Scope, SourceRevision,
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
        .create_project(CommandId::new(), project, "Manual compaction")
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
fn manual_compaction_source_returns_completed_messages_and_queue_less_chat_history() {
    let fixture = source_fixture(true);

    let source = fixture
        .store
        .manual_compaction_source(fixture.project, fixture.seat, Timestamp::now())
        .unwrap();

    assert_eq!(source.source_run(), fixture.run);
    assert_eq!(source.source_attempt(), fixture.attempt);
    let transcript_messages = source
        .transcript_records()
        .iter()
        .map(|record| &record.message)
        .collect::<Vec<_>>();
    assert_eq!(
        transcript_messages,
        fixture.messages.iter().collect::<Vec<_>>()
    );

    let chat_history = source.chat_history_sources();
    assert_eq!(chat_history.len(), 1);
    assert_eq!(chat_history[0].input(), &fixture.input);
    let history_messages = chat_history[0]
        .transcripts()
        .iter()
        .map(|record| &record.message)
        .collect::<Vec<_>>();
    assert_eq!(
        history_messages,
        fixture.messages.iter().collect::<Vec<_>>()
    );
}

#[test]
fn manual_compaction_source_rejects_an_active_run() {
    let fixture = source_fixture(false);

    assert!(matches!(
        fixture
            .store
            .manual_compaction_source(fixture.project, fixture.seat, Timestamp::now()),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn manual_compaction_source_rejects_a_human_controlled_seat() {
    let fixture = source_fixture(true);
    let expires_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5));
    fixture
        .store
        .set_human_control_lease(
            CommandId::new(),
            fixture.project,
            fixture.seat,
            0,
            Some(HumanControlLease {
                project: fixture.project,
                seat: fixture.seat,
                generation: hull_core::Generation::FIRST,
                control_revision: 1,
                expires_at,
            }),
        )
        .unwrap();

    assert!(matches!(
        fixture
            .store
            .manual_compaction_source(fixture.project, fixture.seat, Timestamp::now()),
        Err(StoreError::HumanControlActive)
    ));
}

#[test]
fn clear_transcript_context_persists_boundary_without_deleting_messages() {
    let fixture = source_fixture(true);

    let boundary = fixture
        .store
        .clear_transcript_context(
            fixture.project,
            fixture.seat,
            CommandId::new(),
            Timestamp::now(),
        )
        .unwrap()
        .unwrap();

    assert_eq!(boundary.run, fixture.run);
    assert_eq!(boundary.sequence, 1);
    assert_eq!(
        fixture
            .store
            .transcripts_for_run(fixture.run)
            .unwrap()
            .iter()
            .map(|record| &record.message)
            .collect::<Vec<_>>(),
        fixture.messages.iter().collect::<Vec<_>>()
    );
    let (_, boundaries) = fixture
        .store
        .transcript_clear_context(fixture.project, fixture.seat)
        .unwrap();
    assert_eq!(boundaries, vec![boundary]);
}
