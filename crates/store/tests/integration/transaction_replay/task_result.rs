use super::*;
use hull_core::{ContentBlock, Message, MessageId, Role, RunTarget};
use hull_store::NewRun;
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

    fn append_assistant_result(&self, text: String) {
        let _ = self.append_assistant_result_blocks(vec![ContentBlock::Text { text }]);
    }

    fn append_assistant_result_blocks(&self, blocks: Vec<ContentBlock>) -> MessageId {
        let message_id = MessageId::new();
        let message =
            Message::new(message_id, Role::Assistant, blocks).with_covered_up_to(self.first);
        self.store
            .append_transcript(self.target_run, AttemptId::FIRST, &message)
            .unwrap();
        message_id
    }

    fn read(&self) -> Result<Option<String>, StoreError> {
        let mut request = hull_store::TaskResultPageRequest::Start;
        let mut text = String::new();
        let mut previous_scan = None;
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
                hull_store::TaskResultPage::Scanning { cursor, .. } => {
                    if previous_scan.as_ref() == Some(&cursor) {
                        return Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor));
                    }
                    previous_scan = Some(cursor.clone());
                    request = hull_store::TaskResultPageRequest::Continue(cursor);
                }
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
fn task_result_skips_valid_compaction_summary_after_the_final_reply() {
    let fixture = Fixture::new();
    fixture.append_summary("Summary is not the answer".into());
    assert_eq!(
        fixture.read().unwrap().as_deref(),
        Some("Actual worker result")
    );
}

#[test]
fn task_result_skips_an_oversized_newer_user_message_without_exposing_it() {
    let fixture = Fixture::new();
    fixture.append_summary("sensitive".repeat(150_000));
    assert_eq!(
        fixture.read().unwrap().as_deref(),
        Some("Actual worker result")
    );
}

#[test]
fn task_result_resumes_after_the_raw_json_byte_budget() {
    let fixture = Fixture::new();
    for _ in 0..5 {
        fixture.append_summary("x".repeat(250_000));
    }
    assert_eq!(
        fixture.read().unwrap().as_deref(),
        Some("Actual worker result")
    );
}

#[test]
fn task_result_paginates_oversized_assistant_text_at_utf8_boundaries() {
    let fixture = Fixture::new();
    let expected = format!("{}🧵{}", "a".repeat(8_191), "b".repeat(1_100_000));
    fixture.append_assistant_result(expected.clone());
    let first_scan = fixture
        .store
        .latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Start,
        )
        .unwrap()
        .unwrap();
    let hull_store::TaskResultPage::Scanning { cursor, .. } = first_scan else {
        panic!("oversized candidate must continue validation before publishing text");
    };
    let mut request = hull_store::TaskResultPageRequest::Continue(cursor);
    let first_text_page = loop {
        let page = fixture
            .store
            .latest_task_result_page_for_owner(
                fixture.caller_run,
                fixture.caller,
                fixture.project,
                fixture.target_task,
                request,
            )
            .unwrap()
            .unwrap();
        match page {
            hull_store::TaskResultPage::Scanning { cursor, .. } => {
                request = hull_store::TaskResultPageRequest::Continue(cursor);
            }
            page @ hull_store::TaskResultPage::Text { .. } => break page,
            hull_store::TaskResultPage::NoResult { .. } => {
                panic!("validated oversized assistant result must be returned")
            }
        }
    };
    let hull_store::TaskResultPage::Text {
        text: first_text,
        next_cursor: Some(cursor),
        ..
    } = first_text_page
    else {
        panic!("oversized assistant result should return a bounded first text page");
    };
    assert_eq!(first_text.len(), 8_191);
    let mut cursor_json = serde_json::to_value(&cursor).unwrap();
    assert_eq!(cursor_json["text_offset"].as_u64(), Some(8_191));
    cursor_json["text_offset"] = serde_json::json!(8_192);
    let forged: hull_store::TaskResultCursor = serde_json::from_value(cursor_json.clone()).unwrap();
    assert!(matches!(
        fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Continue(forged),
        ),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
    cursor_json
        .as_object_mut()
        .unwrap()
        .insert("extra".into(), serde_json::json!(true));
    assert!(serde_json::from_value::<hull_store::TaskResultCursor>(cursor_json).is_err());

    assert_eq!(fixture.read().unwrap().as_deref(), Some(expected.as_str()));
}

#[test]
fn task_result_resumes_bounded_search_for_a_later_oversized_text_block() {
    let fixture = Fixture::new();
    let later_text = format!("{}🧵", "x".repeat(1_100_000));
    let message = fixture.append_assistant_result_blocks(vec![
        ContentBlock::Text {
            text: "first block".into(),
        },
        ContentBlock::Text {
            text: later_text.clone(),
        },
    ]);
    let connection =
        rusqlite::Connection::open(fixture.directory.path().join("hull.sqlite3")).unwrap();
    let serialized: String = connection
        .query_row(
            "SELECT message_json FROM transcripts WHERE run_id=?1 AND message_id=?2",
            rusqlite::params![fixture.target_run.to_string(), message.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(serialized.contains('🧵'));
    let escaped = serialized.replace('🧵', r"\uD83E\uDDF5");
    assert!(escaped.contains(r"\uD83E\uDDF5"));
    connection
        .execute(
            "UPDATE transcripts SET message_json=?1 WHERE run_id=?2 AND message_id=?3",
            rusqlite::params![escaped, fixture.target_run.to_string(), message.to_string()],
        )
        .unwrap();
    let mut request = hull_store::TaskResultPageRequest::Start;
    let first_page = loop {
        let page = fixture
            .store
            .latest_task_result_page_for_owner(
                fixture.caller_run,
                fixture.caller,
                fixture.project,
                fixture.target_task,
                request,
            )
            .unwrap()
            .unwrap();
        match page {
            hull_store::TaskResultPage::Scanning { cursor, .. } => {
                request = hull_store::TaskResultPageRequest::Continue(cursor);
            }
            page @ hull_store::TaskResultPage::Text { .. } => break page,
            hull_store::TaskResultPage::NoResult { .. } => {
                panic!("first text block must be returned after validation")
            }
        }
    };
    let hull_store::TaskResultPage::Text {
        text,
        next_cursor: Some(cursor),
        ..
    } = first_page
    else {
        panic!("first text block must be returned with a continuation");
    };
    assert_eq!(text, "first block");

    let mut request = hull_store::TaskResultPageRequest::Continue(cursor);
    let mut saw_scanning = false;
    let later_page = loop {
        let page = fixture
            .store
            .latest_task_result_page_for_owner(
                fixture.caller_run,
                fixture.caller,
                fixture.project,
                fixture.target_task,
                request,
            )
            .unwrap()
            .unwrap();
        match page {
            hull_store::TaskResultPage::Scanning { cursor, .. } => {
                if !saw_scanning {
                    let mut tampered = serde_json::to_value(&cursor).unwrap();
                    tampered["candidate"]["validation_checkpoint"] = serde_json::json!("{}");
                    let forged: hull_store::TaskResultCursor =
                        serde_json::from_value(tampered).unwrap();
                    assert!(matches!(
                        fixture.store.latest_task_result_page_for_owner(
                            fixture.caller_run,
                            fixture.caller,
                            fixture.project,
                            fixture.target_task,
                            hull_store::TaskResultPageRequest::Continue(forged),
                        ),
                        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
                    ));
                }
                saw_scanning = true;
                request = hull_store::TaskResultPageRequest::Continue(cursor);
            }
            page @ hull_store::TaskResultPage::Text { .. } => break page,
            hull_store::TaskResultPage::NoResult { .. } => {
                panic!("later text block must be returned after bounded search")
            }
        }
    };
    let hull_store::TaskResultPage::Text { text, .. } = later_page else {
        panic!("later text block must produce a text page");
    };
    assert!(
        saw_scanning,
        "large next-block search must yield a bounded page"
    );
    assert_eq!(text, "x".repeat(8192));
    let expected = format!("first block{later_text}");
    assert_eq!(fixture.read().unwrap().as_deref(), Some(expected.as_str()));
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
    assert!(matches!(
        fixture.read(),
        Err(StoreError::Read(hull_store::ReadErrorKind::TranscriptGap))
    ));
}

#[test]
fn task_result_resumes_after_the_record_scan_budget() {
    let fixture = Fixture::new();
    for _ in 0..100 {
        fixture.append_summary("x".repeat(9_000));
    }
    let first = fixture
        .store
        .latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Start,
        )
        .unwrap()
        .unwrap();
    let hull_store::TaskResultPage::Scanning { cursor, .. } = first else {
        panic!("the scan should stop at its record budget");
    };
    let second = fixture
        .store
        .latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Continue(cursor),
        )
        .unwrap()
        .unwrap();
    assert!(matches!(second, hull_store::TaskResultPage::Text { .. }));
}

#[test]
fn task_result_rejects_a_forged_scan_position_that_skips_a_newer_answer() {
    let fixture = Fixture::new();
    for _ in 0..50 {
        fixture.append_summary("summary".into());
    }
    fixture.append_assistant_result("Newer answer".into());
    for _ in 0..150 {
        fixture.append_summary("summary".into());
    }
    let page = fixture
        .store
        .latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Start,
        )
        .unwrap()
        .unwrap();
    let hull_store::TaskResultPage::Scanning { cursor, .. } = page else {
        panic!("the bounded scan should return a continuation");
    };
    let mut encoded = serde_json::to_value(&cursor).unwrap();
    assert_eq!(encoded["phase"], "scan");
    assert!(encoded.get("candidate").is_none());
    assert!(encoded["next_sequence"].as_u64().unwrap() > 1);
    encoded["next_sequence"] = serde_json::json!(1);
    let forged = serde_json::from_value(encoded).unwrap();

    assert!(matches!(
        fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Continue(forged),
        ),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
}

#[test]
fn task_result_text_cursor_rejects_a_newer_run_for_the_same_task() {
    let fixture = Fixture::new();
    fixture.append_assistant_result("x".repeat(20_000));
    let first = fixture
        .store
        .latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Start,
        )
        .unwrap()
        .unwrap();
    let hull_store::TaskResultPage::Text {
        next_cursor: Some(cursor),
        ..
    } = first
    else {
        panic!("long result should return a continuation cursor");
    };
    let newer_run = RunId::new();
    fixture
        .store
        .begin_run(&NewRun {
            id: newer_run,
            target: RunTarget::Project {
                project: fixture.project,
                task: fixture.target_task,
            },
            seat: fixture.target,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    let newer_message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "new result".into(),
        }],
    );
    fixture
        .store
        .append_transcript(newer_run, AttemptId::FIRST, &newer_message)
        .unwrap();
    fixture
        .store
        .finish_run(newer_run, RunState::Completed, fixture.target, None)
        .unwrap();
    assert!(matches!(
        fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Continue(cursor),
        ),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
}

#[test]
fn malformed_cursor_key_does_not_block_store_reopen_or_get_replaced() {
    let fixture = Fixture::new();
    for _ in 0..101 {
        fixture.append_summary("summary".into());
    }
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

#[test]
fn task_result_does_not_publish_text_until_oversized_json_is_fully_validated() {
    let fixture = Fixture::new();
    fixture.append_assistant_result("x".repeat(1_100_000));
    let connection =
        rusqlite::Connection::open(fixture.directory.path().join("hull.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE transcripts SET message_json=message_json || '!' WHERE run_id=?1 AND sequence=1",
            [fixture.target_run.to_string()],
        )
        .unwrap();

    let mut request = hull_store::TaskResultPageRequest::Start;
    let mut scan_pages = 0;
    loop {
        match fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            request,
        ) {
            Err(StoreError::Persistence(hull_store::PersistenceError::MalformedRecord)) => break,
            Err(error) => panic!("unexpected task-result error: {error:?}"),
            Ok(Some(hull_store::TaskResultPage::Scanning { cursor, .. })) => {
                scan_pages += 1;
                request = hull_store::TaskResultPageRequest::Continue(cursor);
            }
            Ok(Some(hull_store::TaskResultPage::Text { .. })) => {
                panic!("unvalidated text must not be published")
            }
            Ok(Some(hull_store::TaskResultPage::NoResult { .. })) | Ok(None) => {
                panic!("malformed task result must not be reported as absent")
            }
        }
    }
    assert!(
        scan_pages > 0,
        "validation must yield a bounded continuation"
    );
}

#[test]
fn task_result_rejects_a_forged_validation_checkpoint() {
    let fixture = Fixture::new();
    fixture.append_summary("x".repeat(1_100_000));
    let page = fixture
        .store
        .latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Start,
        )
        .unwrap()
        .unwrap();
    let hull_store::TaskResultPage::Scanning { cursor, .. } = page else {
        panic!("oversized validation must return a continuation");
    };
    let mut serialized = serde_json::to_value(cursor).unwrap();
    serialized["candidate"]["validation_checkpoint"] = serde_json::json!("{}");
    let forged = serde_json::from_value(serialized).unwrap();
    assert!(matches!(
        fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            hull_store::TaskResultPageRequest::Continue(forged),
        ),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
}
