use super::*;
use crate::{AttemptId, CreateTaskWithInput, RunState};
use hull_core::{ContentBlock, Message, MessageId, Role, SeatAttention, TaskId};
use tempfile::TempDir;

struct SourceFixture {
    _directory: TempDir,
    store: Store,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    messages: Vec<Message>,
}

fn source_fixture(completed: bool) -> SourceFixture {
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

    let input = vec![Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "the authored chat prompt".to_owned(),
        }],
    )];
    store
        .create_task_with_input(CreateTaskWithInput {
            project,
            task,
            title: "Queue-less chat".to_owned(),
            owner: seat,
            input,
        })
        .unwrap();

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
        task,
        run,
        messages,
    }
}

#[test]
fn rewound_runs_do_not_drive_seat_attention_or_hide_a_rerun_task_input() {
    let fixture = source_fixture(true);
    let failed = RunId::new();
    fixture
        .store
        .begin_run(&crate::NewRun {
            id: failed,
            target: hull_core::RunTarget::Project {
                project: fixture.project,
                task: fixture.task,
            },
            seat: fixture.seat,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    fixture
        .store
        .finish_run(
            failed,
            RunState::Failed,
            fixture.seat,
            Some("failed branch"),
        )
        .unwrap();

    fixture
        .store
        .rewind_chat(
            Some(fixture.project),
            fixture.seat,
            fixture.messages[0].id(),
        )
        .unwrap();
    assert_eq!(
        fixture
            .store
            .seat_view_snapshot(fixture.project, 100)
            .unwrap()
            .seats[0]
            .attention,
        SeatAttention::None
    );

    let rerun = RunId::new();
    fixture
        .store
        .begin_run(&crate::NewRun {
            id: rerun,
            target: hull_core::RunTarget::Project {
                project: fixture.project,
                task: fixture.task,
            },
            seat: fixture.seat,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    fixture
        .store
        .finish_run(rerun, RunState::Completed, fixture.seat, None)
        .unwrap();
    assert!(
        fixture
            .store
            .chat_history_candidates(Some(fixture.project), Some(fixture.seat), None, 100)
            .unwrap()
            .iter()
            .any(|candidate| candidate.run == rerun
                && matches!(candidate.source, crate::ChatHistorySource::TaskInput(_)))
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
        Err(StoreError::Run(crate::RunErrorKind::InvalidTransition))
    ));
    assert!(matches!(
        fixture
            .store
            .clear_transcript_context(Some(fixture.project), fixture.seat),
        Err(StoreError::Run(crate::RunErrorKind::InvalidTransition))
    ));
}

#[test]
fn positive_context_marker_still_hides_earlier_transcripts() {
    let fixture = source_fixture(true);
    let connection =
        rusqlite::Connection::open(fixture._directory.path().join("store.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE seats SET context_start_id=?1 WHERE id=?2",
            params![i64::MAX, fixture.seat.to_string()],
        )
        .unwrap();

    assert!(
        fixture
            .store
            .seat_transcript_run_sources(Some(fixture.project), fixture.seat)
            .unwrap()
            .is_empty()
    );
    assert!(
        fixture
            .store
            .completed_chat_history(fixture.project, fixture.seat)
            .unwrap()
            .iter()
            .all(|(input, transcripts)| input.is_none() && transcripts.is_empty())
    );
}

#[test]
fn clearing_the_hull_chat_hides_earlier_runs_and_keeps_them_stored() {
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
            text: "Before the clear".to_owned(),
        }],
    );
    store
        .append_transcript(run, AttemptId::FIRST, &message)
        .unwrap();
    store
        .finish_run(run, RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
    let empty_run = RunId::new();
    store
        .begin_run(&crate::NewRun {
            id: empty_run,
            target: hull_core::RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    store
        .finish_run(empty_run, RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
    assert_eq!(
        store
            .seat_transcript_run_sources(None, SeatId::HULL_LEAD)
            .unwrap()
            .len(),
        2
    );

    store
        .clear_transcript_context(None, SeatId::HULL_LEAD)
        .unwrap();

    assert!(
        store
            .seat_transcript_run_sources(None, SeatId::HULL_LEAD)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .host_chat_history()
            .unwrap()
            .iter()
            .all(|(_, transcripts)| transcripts.is_empty())
    );
    assert!(store.run_record(None, run).unwrap().is_some());
}

fn text(role: Role, text: &str) -> Message {
    Message::new(
        MessageId::new(),
        role,
        vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    )
}

/// Completes one Hull chat run holding `messages`.
fn host_run(store: &Store, messages: &[&Message]) {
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
    for message in messages {
        store
            .append_transcript(run, AttemptId::FIRST, message)
            .unwrap();
    }
    store
        .finish_run(run, RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
}

fn history_messages(history: Vec<ChatHistory>) -> Vec<Message> {
    history
        .into_iter()
        .flat_map(|(_, records)| records.into_iter().map(|record| record.message))
        .collect()
}

#[test]
fn history_resumes_from_the_newest_summary_across_run_boundaries() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("store.sqlite3")).unwrap();
    let old = text(Role::User, "old");
    let covered = text(Role::Assistant, "covered");
    let summary = text(Role::Assistant, "summary").with_covered_up_to(covered.id());
    let after = text(Role::User, "after the summary");
    let later = text(Role::User, "a later short run");
    host_run(&store, &[&old, &covered, &summary]);
    host_run(&store, &[&after]);
    host_run(&store, &[&later]);

    let (summary_id, covered_id, history) = store
        .chat_history_from_summary(None, SeatId::HULL_LEAD)
        .unwrap()
        .unwrap();

    assert_eq!((summary_id, covered_id), (summary.id(), covered.id()));
    assert_eq!(
        history_messages(history),
        vec![covered, summary, after, later]
    );
    assert_eq!(
        history_messages(store.host_chat_history().unwrap()).len(),
        5
    );
}

#[test]
fn history_ignores_summaries_whose_target_is_outside_the_context() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("store.sqlite3")).unwrap();
    let covered = text(Role::Assistant, "covered");
    let summary = text(Role::Assistant, "summary").with_covered_up_to(covered.id());
    host_run(&store, &[&covered]);
    host_run(&store, &[&summary]);
    assert!(
        store
            .chat_history_from_summary(None, SeatId::HULL_LEAD)
            .unwrap()
            .is_some()
    );

    store
        .clear_transcript_context(None, SeatId::HULL_LEAD)
        .unwrap();
    host_run(&store, &[&summary]);

    assert!(
        store
            .chat_history_from_summary(None, SeatId::HULL_LEAD)
            .unwrap()
            .is_none()
    );
}

#[test]
fn project_history_resumes_without_the_covered_task_input() {
    let fixture = source_fixture(true);
    let covered = fixture.messages[1].clone();
    let summary = text(Role::Assistant, "summary").with_covered_up_to(covered.id());
    let task = TaskId::new();
    fixture
        .store
        .create_task_with_input(CreateTaskWithInput {
            project: fixture.project,
            task,
            title: "Second".to_owned(),
            owner: fixture.seat,
            input: vec![text(Role::User, "second task input")],
        })
        .unwrap();
    let run = RunId::new();
    fixture
        .store
        .begin_run(&crate::NewRun {
            id: run,
            target: hull_core::RunTarget::Project {
                project: fixture.project,
                task,
            },
            seat: fixture.seat,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    fixture
        .store
        .append_transcript(run, AttemptId::FIRST, &summary)
        .unwrap();
    fixture
        .store
        .finish_run(run, RunState::Completed, fixture.seat, None)
        .unwrap();

    let (_, _, history) = fixture
        .store
        .chat_history_from_summary(Some(fixture.project), fixture.seat)
        .unwrap()
        .unwrap();

    assert_eq!(history.len(), 2);
    assert!(history[0].0.is_none());
    assert_eq!(history[0].1.len(), 1);
    assert_eq!(history[0].1[0].message, covered);
    assert_eq!(history[1].0.as_ref().unwrap().len(), 1);
    assert_eq!(history[1].1[0].message, summary);
}

#[test]
fn rewinding_ends_the_chat_at_a_message_and_a_later_summary_stays_contiguous() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("store.sqlite3")).unwrap();
    let (first, reply, wrong, wrong_reply) = (
        text(Role::User, "first"),
        text(Role::Assistant, "reply"),
        text(Role::User, "wrong"),
        text(Role::Assistant, "wrong reply"),
    );
    host_run(&store, &[&first, &reply, &wrong, &wrong_reply]);
    let later = text(Role::User, "later");
    host_run(&store, &[&later]);
    let ids = |store: &Store| -> Vec<MessageId> {
        history_messages(store.host_chat_history().unwrap())
            .iter()
            .map(Message::id)
            .collect()
    };

    assert_eq!(
        store
            .rewind_chat(None, SeatId::HULL_LEAD, wrong.id())
            .unwrap(),
        Some(wrong.clone())
    );
    assert_eq!(ids(&store), [first.id(), reply.id()]);
    assert_eq!(
        store
            .seat_transcript_run_sources(None, SeatId::HULL_LEAD)
            .unwrap()
            .len(),
        1,
        "the later run is out of the chat"
    );

    // A manual compaction summary lands on the run holding the kept rows, with no sequence gap.
    let summary = text(Role::Assistant, "summary").with_covered_up_to(reply.id());
    let run = store
        .seat_transcript_run_sources(None, SeatId::HULL_LEAD)
        .unwrap()[0]
        .run;
    store
        .append_transcript(run, AttemptId::FIRST, &summary)
        .unwrap();
    let sequences: Vec<u64> = store
        .context_transcripts(SeatId::HULL_LEAD, run)
        .unwrap()
        .iter()
        .map(|record| record.sequence)
        .collect();
    assert_eq!(sequences, [0, 1, 2]);

    assert!(matches!(
        store.rewind_chat(None, SeatId::HULL_LEAD, wrong.id()),
        Err(StoreError::Run(crate::RunErrorKind::NotFound))
    ));
}

#[test]
fn rewinding_a_task_input_message_removes_it_from_the_next_run() {
    let fixture = source_fixture(true);
    let SourceFixture {
        store,
        project,
        seat,
        run,
        ..
    } = &fixture;
    let source = store
        .seat_transcript_run_sources(Some(*project), *seat)
        .unwrap()
        .remove(0);
    let input = source.input.unwrap().remove(0);

    let returned = store
        .rewind_chat(Some(*project), *seat, input.id())
        .unwrap();

    assert_eq!(returned, Some(input));
    assert!(
        store
            .seat_transcript_run_sources(Some(*project), *seat)
            .unwrap()
            .is_empty()
    );
    let task = source.task.unwrap();
    assert_eq!(store.task_input(*project, task).unwrap(), Some(Vec::new()));
    assert!(store.run_record(Some(*project), *run).unwrap().is_some());
}

#[test]
fn history_keeps_what_a_failed_stopped_or_interrupted_run_confirmed_until_clear_or_rewind() {
    let fixture = source_fixture(false);
    fixture
        .store
        .finish_run(fixture.run, RunState::Failed, fixture.seat, None)
        .unwrap();
    let texts = |fixture: &SourceFixture| {
        history_messages(
            fixture
                .store
                .completed_chat_history(fixture.project, fixture.seat)
                .unwrap(),
        )
        .len()
    };
    assert_eq!(texts(&fixture), 2, "both transcript rows");

    fixture
        .store
        .rewind_chat(
            Some(fixture.project),
            fixture.seat,
            fixture.messages[0].id(),
        )
        .unwrap();
    assert_eq!(texts(&fixture), 0, "rewind drops the failed run's rows");

    let fixture = source_fixture(false);
    fixture
        .store
        .finish_run(fixture.run, RunState::Cancelled, fixture.seat, None)
        .unwrap();
    assert_eq!(texts(&fixture), 2);
    fixture
        .store
        .clear_transcript_context(Some(fixture.project), fixture.seat)
        .unwrap();
    assert_eq!(texts(&fixture), 0, "clear drops the stopped run's rows");
}
