use super::*;
use hull_core::{ContentBlock, Message, MessageId, Role};

struct Fixture {
    directory: TempDir,
    store: Store,
    project: ProjectId,
    caller: SeatId,
    caller_run: RunId,
    target: SeatId,
    target_run: RunId,
    target_task: TaskId,
    first: MessageId,
}

impl Fixture {
    fn new() -> Self {
        let directory = TempDir::new().unwrap();
        let store = open_store(&directory);
        let project = create_project(&store);
        let caller = SeatId::new();
        let (caller_run, _) = start_attempt(&store, project, caller);
        let target = SeatId::new();
        let (target_run, attempt, target_task) = start_attempt_with_source(&store, project, target);
        let message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "Actual worker result".into(),
            }],
        );
        let first = message.id();
        store
            .append_transcript(target_run, attempt, &message)
            .unwrap();
        store
            .finish_run(target_run, RunState::Completed, target, None)
            .unwrap();
        Self {
            directory,
            store,
            project,
            caller,
            caller_run,
            target,
            target_run,
            target_task,
            first,
        }
    }

    fn append_summary(&self, text: String) {
        let message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text { text }],
        )
        .with_covered_up_to(self.first);
        self.store
            .append_transcript(self.target_run, AttemptId::FIRST, &message)
            .unwrap();
    }

    fn read(&self) -> Result<Option<String>, StoreError> {
        self.store
            .latest_task_result_for_owner(
                self.caller_run,
                self.caller,
                self.project,
                self.target_task,
            )
            .unwrap()
            .unwrap()
            .1
            .map(|result| result.map(|(_, text)| text))
    }
}

#[test]
fn task_result_skips_valid_compaction_summary_after_the_final_reply() {
    let fixture = Fixture::new();
    fixture.append_summary("Summary is not the answer".into());
    assert_eq!(
        fixture.read().unwrap().as_deref(),
        Some("Actual worker result")
    );
}

#[test]
fn task_result_rejects_an_oversized_newer_message_without_exposing_it() {
    let fixture = Fixture::new();
    fixture.append_summary("sensitive".repeat(150_000));
    assert!(matches!(fixture.read(), Err(StoreError::LimitExceeded)));
}

#[test]
fn task_result_enforces_a_cumulative_byte_limit() {
    let fixture = Fixture::new();
    fixture.append_summary("a".repeat(550_000));
    fixture.append_summary("b".repeat(550_000));
    assert!(matches!(fixture.read(), Err(StoreError::LimitExceeded)));
}

#[test]
fn task_result_rejects_malformed_newer_message() {
    let fixture = Fixture::new();
    fixture.append_summary("A valid summary".into());
    let connection =
        rusqlite::Connection::open(fixture.directory.path().join("hull.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE transcripts SET message_json='not-json' WHERE run_id=?1 AND sequence=1",
            [fixture.target_run.to_string()],
        )
        .unwrap();
    assert!(fixture.read().is_err());
    connection.execute(
        "UPDATE transcripts SET message_json=?1 WHERE run_id=?2 AND sequence=1",
        rusqlite::params![r#"{"id":"00000000-0000-0000-0000-000000000000","role":"assistant","role":"user","content":[]}"#, fixture.target_run.to_string()],
    ).unwrap();
    assert!(
        fixture.read().is_err(),
        "duplicate role fields must not select an unverified message"
    );
}

#[test]
fn task_result_accepts_an_admitted_transcript_starting_at_sequence_one() {
    let fixture = Fixture::new();
    let (task, run) = create_run(&fixture.store, fixture.project, SeatId::new());
    let initial = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Initial message".into(),
        }],
    );
    fixture
        .store
        .admit_generate(
            &run,
            hull_store::GenerateAdmissionOptions {
                initial_user_turn: Some(&initial),
                ..Default::default()
            },
        )
        .unwrap();
    fixture
        .store
        .finish_run(run.id, RunState::Completed, run.seat, None)
        .unwrap();
    let (record, result) = fixture
        .store
        .latest_task_result_for_owner(fixture.caller_run, fixture.caller, fixture.project, task)
        .unwrap()
        .unwrap();
    assert_eq!(record.context.run, run.id);
    assert_eq!(result.unwrap(), None);
}

#[test]
fn task_result_rejects_a_gap_in_reverse_transcript_sequence() {
    let fixture = Fixture::new();
    fixture.append_summary("First summary".into());
    fixture.append_summary("Second summary".into());
    let connection =
        rusqlite::Connection::open(fixture.directory.path().join("hull.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE transcripts SET sequence=3 WHERE run_id=?1 AND sequence=2",
            [fixture.target_run.to_string()],
        )
        .unwrap();
    assert!(matches!(fixture.read(), Err(StoreError::TranscriptGap)));
}

#[test]
fn task_result_fails_closed_when_reverse_scan_is_exhausted() {
    let fixture = Fixture::new();
    for _ in 0..100 {
        fixture.append_summary("x".repeat(9_000));
    }
    assert!(matches!(fixture.read(), Err(StoreError::LimitExceeded)));
}

#[test]
fn task_result_requires_the_live_run_owner() {
    let fixture = Fixture::new();
    assert!(matches!(
        fixture.store.latest_task_result_for_owner(
            fixture.caller_run,
            fixture.target,
            fixture.project,
            fixture.target_task,
        ),
        Err(StoreError::WrongOwner)
    ));
    fixture
        .store
        .finish_run(
            fixture.caller_run,
            RunState::Completed,
            fixture.caller,
            None,
        )
        .unwrap();
    assert!(matches!(
        fixture.store.latest_task_result_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
        ),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn task_result_rejects_completed_and_running_runs_whose_seat_left_the_project() {
    for state in ["completed", "running"] {
        assert_moved_seat_is_rejected(state);
    }
}

fn assert_moved_seat_is_rejected(state: &str) {
    let fixture = Fixture::new();
    let other_project = ProjectId::new();
    let other_root = fixture.directory.path().join("other-seat-project");
    std::fs::create_dir(&other_root).unwrap();
    fixture
        .store
        .create_project(
            CommandId::new(),
            other_project,
            "Other project",
            &other_root,
        )
        .unwrap();
    let connection =
        rusqlite::Connection::open(fixture.directory.path().join("hull.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE seats SET project_id=?1 WHERE id=?2",
            rusqlite::params![other_project.to_string(), fixture.target.to_string()],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE runs SET state=?1 WHERE id=?2",
            rusqlite::params![state, fixture.target_run.to_string()],
        )
        .unwrap();
    assert!(matches!(
        fixture.store.latest_task_result_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
        ),
        Err(StoreError::SeatNotFound)
    ));
}

#[test]
fn task_result_rejects_cross_project_access() {
    let fixture = Fixture::new();
    let other_project = ProjectId::new();
    let other_root = fixture.directory.path().join("other-project");
    std::fs::create_dir(&other_root).unwrap();
    fixture
        .store
        .create_project(
            CommandId::new(),
            other_project,
            "Other project",
            &other_root,
        )
        .unwrap();
    assert!(matches!(
        fixture.store.latest_task_result_for_owner(
            fixture.caller_run,
            fixture.caller,
            other_project,
            fixture.target_task,
        ),
        Err(StoreError::ProjectNotFound)
    ));
    let (foreign_task, _) = create_run(&fixture.store, other_project, SeatId::new());
    assert!(
        fixture
            .store
            .latest_task_result_for_owner(
                fixture.caller_run,
                fixture.caller,
                fixture.project,
                foreign_task,
            )
            .unwrap()
            .is_none()
    );
}
