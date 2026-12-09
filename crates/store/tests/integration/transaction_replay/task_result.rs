use super::*;
use hull_core::{ContentBlock, Message, MessageId, Role};
use std::os::unix::fs::PermissionsExt;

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
        Self::with_blocks(vec!["Actual worker result".into()])
    }

    fn with_blocks(blocks: Vec<String>) -> Self {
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
            blocks
                .into_iter()
                .map(|text| ContentBlock::Text { text })
                .collect(),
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
        let mut request = hull_store::TaskResultPageRequest::Start;
        let mut text = String::new();
        loop {
            let page = self
                .store
                .latest_task_result_page_for_owner(
                    self.caller_run,
                    self.caller,
                    self.project,
                    self.target_task,
                    request,
                )?
                .ok_or(StoreError::Persistence(
                    hull_store::PersistenceError::MalformedRecord,
                ))?;
            match page {
                hull_store::TaskResultPage::NoResult { .. } => return Ok(None),
                hull_store::TaskResultPage::Text {
                    text: page_text,
                    next_cursor,
                    ..
                } => {
                    assert!(!page_text.is_empty());
                    assert!(page_text.len() <= 8192);
                    text.push_str(&page_text);
                    if let Some(cursor) = next_cursor {
                        request = hull_store::TaskResultPageRequest::Continue(cursor);
                    } else {
                        return Ok(Some(text));
                    }
                }
            }
        }
    }
}

#[test]
fn task_result_pages_return_the_exact_multi_block_reply() {
    let blocks = vec!["é".repeat(5000), "ü\n\"".repeat(3000), "end".into()];
    let fixture = Fixture::with_blocks(blocks.clone());
    assert_eq!(fixture.read().unwrap(), Some(blocks.concat()));
}

#[test]
fn task_result_tokens_are_bound_to_the_page_and_the_transcript() {
    let fixture = Fixture::with_blocks(vec!["x".repeat(20_000)]);
    let read = |request| {
        fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            request,
        )
    };
    let hull_store::TaskResultPage::Text {
        next_cursor: Some(cursor),
        ..
    } = read(hull_store::TaskResultPageRequest::Start)
        .unwrap()
        .unwrap()
    else {
        panic!("a long reply continues")
    };
    let token = serde_json::to_string(&cursor).unwrap();
    let token = token.trim_matches('"');
    let (offset, mac) = token.split_once('.').unwrap();
    let forged: hull_store::TaskResultCursor =
        serde_json::from_value(format!("{}.{mac}", offset.parse::<u64>().unwrap() + 1).into())
            .unwrap();
    assert!(matches!(
        read(hull_store::TaskResultPageRequest::Continue(forged)),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
    fixture.append_summary("A later summary".into());
    assert!(matches!(
        read(hull_store::TaskResultPageRequest::Continue(cursor)),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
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
    let committed = fixture.store.transcripts_for_run(run.id).unwrap();
    assert_eq!(committed.len(), 1);
    assert_eq!(committed[0].sequence, 1);
    assert_eq!(committed[0].message, initial);
    fixture
        .store
        .finish_run(run.id, RunState::Completed, run.seat, None)
        .unwrap();
    let page = fixture
        .store
        .latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            task,
            hull_store::TaskResultPageRequest::Start,
        )
        .unwrap()
        .unwrap();
    assert!(matches!(
        page,
        hull_store::TaskResultPage::NoResult { run: record } if record.context.run == run.id
    ));
}

#[test]
fn malformed_cursor_key_does_not_block_store_reopen_or_get_replaced() {
    let fixture = Fixture::with_blocks(vec!["x".repeat(20_000)]);
    let database = fixture.directory.path().join("hull.sqlite3");
    let key_path = fixture
        .directory
        .path()
        .join("hull.sqlite3.task-result-cursor-key");
    let hull_seat = fixture.store.hull_seat_id();
    let original = b"preserve the malformed key";
    std::fs::write(&key_path, original).unwrap();
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    assert!(matches!(
        fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Start,
        ),
        Err(StoreError::Read(
            hull_store::ReadErrorKind::CursorSigningUnavailable
        ))
    ));
    assert_eq!(std::fs::read(&key_path).unwrap(), original);
    drop(fixture.store);

    let reopened = Store::open(database).unwrap();
    assert_eq!(reopened.hull_seat_id(), hull_seat);
    assert_eq!(std::fs::read(key_path).unwrap(), original);
}

#[test]
fn task_result_requires_the_live_run_owner() {
    let fixture = Fixture::new();
    assert!(matches!(
        fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.target,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Start,
        ),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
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
        fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Start,
        ),
        Err(StoreError::Run(hull_store::RunErrorKind::InvalidTransition))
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
        .create_project(other_project, "Other project", &other_root)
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
        fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Start,
        ),
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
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
        .create_project(other_project, "Other project", &other_root)
        .unwrap();
    assert!(matches!(
        fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            other_project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Start,
        ),
        Err(StoreError::Project(hull_store::ProjectErrorKind::NotFound))
    ));
    let (foreign_task, _) = create_run(&fixture.store, other_project, SeatId::new());
    assert!(
        fixture
            .store
            .latest_task_result_page_for_owner(
                fixture.caller_run,
                fixture.caller,
                fixture.project,
                foreign_task,
                hull_store::TaskResultPageRequest::Start,
            )
            .unwrap()
            .is_none()
    );
}
