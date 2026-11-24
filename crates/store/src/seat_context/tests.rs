use super::*;
use crate::{AttemptId, ContentHash, CreateTaskWithInput, ProjectRelativePath, RunState};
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
            project,
            "Manual compaction",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(project, seat, "Worker", "worker")
        .unwrap();

    let input = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .unwrap(),
        content_hash: ContentHash::sha256(b"the authored chat prompt"),
        media_type: Some("application/json".to_owned()),
        integrity_commitment: None,
    };
    store
        .create_task_with_input(CreateTaskWithInput {
            project,
            task,
            title: "Queue-less chat".to_owned(),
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
    let run = RunId::new();
    store
        .begin_run(&crate::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    let attempt = AttemptId::FIRST;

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
        store.append_transcript(run, attempt, message).unwrap();
    }

    if completed {
        store
            .finish_run(run, RunState::Completed, seat, None)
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
        .completed_chat_history(fixture.project, fixture.seat)
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].0.as_ref(), Some(&fixture.input));
    let messages = history[0]
        .1
        .iter()
        .map(|record| &record.message)
        .collect::<Vec<_>>();
    assert_eq!(messages, fixture.messages.iter().collect::<Vec<_>>());
    assert!(
        history[0]
            .1
            .iter()
            .all(|record| record.committed_at.is_none())
    );

    fixture
        .store
        .clear_transcript_context(fixture.project, fixture.seat)
        .unwrap();
    let cleared = fixture
        .store
        .completed_chat_history(fixture.project, fixture.seat)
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

    let target = fixture
        .store
        .manual_compaction_target(fixture.project, fixture.seat)
        .unwrap();
    assert_eq!(
        (target.context.run, target.attempt),
        (fixture.run, fixture.attempt)
    );
}

#[test]
fn chat_history_reads_one_snapshot_during_a_concurrent_commit() {
    let fixture = source_fixture(true);
    assert_history_snapshot(
        &fixture.store,
        fixture._directory.path(),
        fixture.run,
        &fixture.messages[0],
        || {
            fixture
                .store
                .completed_chat_history(fixture.project, fixture.seat)
                .unwrap()
        },
    );
}

#[test]
fn host_history_reads_one_snapshot_during_a_concurrent_commit() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("store.sqlite3")).unwrap();
    let run = RunId::new();
    store
        .begin_run(&crate::NewRun {
            id: run,
            target: hull_core::RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Before commit".to_owned(),
        }],
    );
    store
        .append_transcript(run, AttemptId::FIRST, &message)
        .unwrap();
    store
        .finish_run(run, RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
    assert_history_snapshot(&store, directory.path(), run, &message, || {
        store.host_chat_history().unwrap()
    });
}

fn assert_history_snapshot(
    store: &Store,
    directory: &std::path::Path,
    run: RunId,
    original: &Message,
    history: impl Fn() -> Vec<ChatHistory>,
) {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use std::sync::mpsc;
    use std::time::Duration;
    let replacement = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "Committed concurrently".to_owned(),
        }],
    );
    let database = directory.join("store.sqlite3");
    let run = run.to_string();
    let encoded = serde_json::to_string(&replacement).unwrap();
    let (start_tx, start_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        let connection = rusqlite::Connection::open(database).unwrap();
        connection.busy_timeout(Duration::from_secs(5)).unwrap();
        start_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        connection
            .execute(
                "UPDATE transcripts SET message_json=?1 WHERE run_id=?2 AND sequence=0",
                params![encoded, run],
            )
            .unwrap();
        done_tx.send(()).unwrap();
    });
    let mut triggered = false;
    store
        .with_connection(|connection| {
            connection.authorizer(Some(move |context: AuthContext<'_>| {
                if !triggered
                    && matches!(
                        context.action,
                        AuthAction::Read {
                            table_name: "transcripts",
                            column_name: "sequence"
                        }
                    )
                {
                    triggered = true;
                    start_tx.send(()).unwrap();
                    done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                Authorization::Allow
            }))?;
            Ok(())
        })
        .unwrap();
    let before = history();
    writer.join().unwrap();
    store
        .with_connection(|connection| {
            connection.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(&before[0].1[0].message, original);
    let later = history();
    assert_eq!(later[0].1[0].message, replacement);
}

#[test]
fn chat_history_rejects_malformed_persisted_messages() {
    let fixture = source_fixture(true);
    let connection =
        rusqlite::Connection::open(fixture._directory.path().join("store.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE transcripts SET message_json='not json' WHERE run_id=?1 AND sequence=0",
            [fixture.run.to_string()],
        )
        .unwrap();
    assert!(
        fixture
            .store
            .completed_chat_history(fixture.project, fixture.seat)
            .is_err()
    );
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

fn complete_transcript_run(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    messages: &[Message],
) {
    store
        .begin_run(&crate::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    for message in messages {
        store
            .append_transcript(run, AttemptId::FIRST, message)
            .unwrap();
    }
    store
        .finish_run(run, RunState::Completed, seat, None)
        .unwrap();
}

#[test]
fn completed_chat_history_projection_returns_summary_target_and_uncovered_suffix() {
    let fixture = source_fixture_base();
    let run = RunId::new();
    let prefix = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "covered older context".to_owned(),
        }],
    );
    let target = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "covered endpoint".to_owned(),
        }],
    );
    let summary = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "durable summary".to_owned(),
        }],
    )
    .with_covered_up_to(target.id());
    let suffix = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "uncovered latest question".to_owned(),
        }],
    );
    let messages = [prefix, target.clone(), summary.clone(), suffix.clone()];
    complete_transcript_run(
        &fixture.store,
        fixture.project,
        fixture.seat,
        fixture.task,
        run,
        &messages,
    );

    let projection = fixture
        .store
        .completed_chat_history_projection(fixture.project, fixture.seat)
        .unwrap()
        .unwrap();
    assert_eq!(projection.summary_id, summary.id());
    assert_eq!(projection.covered_up_to, target.id());
    assert_eq!(projection.history.len(), 1);
    assert!(projection.history[0].0.is_none());
    let projected_messages = projection.history[0]
        .1
        .iter()
        .map(|record| &record.message)
        .collect::<Vec<_>>();
    assert_eq!(projected_messages, vec![&target, &summary, &suffix]);

    let exhaustive = fixture
        .store
        .completed_chat_history(fixture.project, fixture.seat)
        .unwrap();
    let all_messages = exhaustive[0]
        .1
        .iter()
        .map(|record| &record.message)
        .collect::<Vec<_>>();
    assert_eq!(all_messages, messages.iter().collect::<Vec<_>>());
}

#[test]
fn completed_chat_history_projection_falls_back_for_cross_run_coverage() {
    let fixture = source_fixture_base();
    let target_run = RunId::new();
    let target = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "older run".to_owned(),
        }],
    );
    complete_transcript_run(
        &fixture.store,
        fixture.project,
        fixture.seat,
        fixture.task,
        target_run,
        std::slice::from_ref(&target),
    );

    let next_task = TaskId::new();
    let next_input = ArtifactRef {
        path: ProjectRelativePath::new(format!(
            "{}/work-execution-inputs/{next_task}.json",
            fixture.project
        ))
        .unwrap(),
        content_hash: ContentHash::sha256(b"next task input"),
        media_type: Some("application/json".to_owned()),
        integrity_commitment: None,
    };
    fixture
        .store
        .create_task_with_input(CreateTaskWithInput {
            project: fixture.project,
            task: next_task,
            title: "Next task".to_owned(),
            owner: fixture.seat,
            input: next_input,
        })
        .unwrap();
    let summary_run = RunId::new();
    let summary = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "summary across runs".to_owned(),
        }],
    )
    .with_covered_up_to(target.id());
    complete_transcript_run(
        &fixture.store,
        fixture.project,
        fixture.seat,
        next_task,
        summary_run,
        std::slice::from_ref(&summary),
    );

    assert_eq!(
        fixture
            .store
            .completed_chat_history_projection(fixture.project, fixture.seat)
            .unwrap(),
        None
    );
    let exhaustive = fixture
        .store
        .completed_chat_history(fixture.project, fixture.seat)
        .unwrap();
    assert_eq!(exhaustive.len(), 2);
    assert_eq!(exhaustive[0].1[0].message, target);
    assert_eq!(exhaustive[1].1[0].message, summary);
}

#[test]
fn completed_chat_history_projection_is_absent_without_a_compaction_summary() {
    let fixture = source_fixture(true);
    assert_eq!(
        fixture
            .store
            .completed_chat_history_projection(fixture.project, fixture.seat)
            .unwrap(),
        None
    );
}

#[test]
fn completed_chat_history_projection_falls_back_when_suffix_exceeds_its_bound() {
    let fixture = source_fixture_base();
    let target = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "covered endpoint".to_owned(),
        }],
    );
    let mut messages = vec![target.clone()];
    for index in 0..1_023 {
        messages.push(Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: format!("uncovered message {index}"),
            }],
        ));
    }
    let summary = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "summary beyond candidate bound".to_owned(),
        }],
    )
    .with_covered_up_to(target.id());
    messages.push(summary.clone());
    complete_transcript_run(
        &fixture.store,
        fixture.project,
        fixture.seat,
        fixture.task,
        RunId::new(),
        &messages,
    );

    assert_eq!(
        fixture
            .store
            .completed_chat_history_projection(fixture.project, fixture.seat)
            .unwrap(),
        None
    );
    let exhaustive = fixture
        .store
        .completed_chat_history(fixture.project, fixture.seat)
        .unwrap();
    assert_eq!(exhaustive[0].1.len(), 1_025);
    assert_eq!(exhaustive[0].1[0].message, target);
    assert_eq!(exhaustive[0].1[1_024].message, summary);
}
