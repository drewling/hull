#![cfg(test)]

mod held_progress;
mod pending_admission;
mod task_scope;
mod user_profile_api;

mod away;
mod completed_results;
mod coordinator;
mod decisions;
mod project_lead;
mod project_roster;
mod project_tree;
mod restart_recovery;
mod seat_todo;
mod seat_view_acceptance;
mod transaction_replay;
mod transactions;
mod workflows;

use hull_core::{
    Actor, AnswerOrigin, AttemptId, BlockedWorkContext, CommandId, ContentBlock, CreateWorkInput,
    DecisionAnswer, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionResponsePayload,
    DecisionRevision, DecisionScope, DecisionSource, DecisionState, DecisionUrgency, DecisionValue,
    Message, MessageId, ProjectId, Role, RunId, RunTarget, Scope, SeatId, TaskId, Timestamp,
    ToolCall, ToolCallId, ToolOutcome, ToolResult, WakeId,
};
use hull_store::{
    AnswerDecisionInput, DecisionReadScope, DecisionRecord, NewRun, PendingMessage, Store,
    StoreError, WakeIntent,
};
use tempfile::TempDir;

fn pending_wakes(store: &Store, project: ProjectId) -> Result<Vec<WakeIntent>, StoreError> {
    let due = Timestamp::from_utc(jiff::Timestamp::MAX).unwrap();
    store.pending_wakes_due(project, due, 10_000)
}

fn host_wakes(store: &Store) -> Vec<WakeIntent> {
    store
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .unwrap()
        .wakes
}

fn work_input() -> Vec<Message> {
    vec![Message::from_text(Role::User, "Do the requested work.")]
}

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("Store opens")
}

fn sql(directory: &TempDir) -> rusqlite::Connection {
    rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap()
}

/// A new project with its own folder under `parent`.
fn create_project(store: &Store, parent: &std::path::Path) -> ProjectId {
    let project = ProjectId::new();
    let root = parent.join(format!("project-{project}"));
    std::fs::create_dir_all(&root).unwrap();
    store.create_project(project, "Project", &root).unwrap();
    project
}

fn seat(store: &Store, project: ProjectId, name: &str) -> SeatId {
    let seat = SeatId::new();
    store.create_seat(project, seat, name, "worker").unwrap();
    seat
}

/// A store holding one project with one worker seat.
fn team() -> (TempDir, Store, ProjectId, SeatId) {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store, directory.path());
    let owner = seat(&store, project, "Worker");
    (directory, store, project, owner)
}

fn work(project: ProjectId, task: TaskId, owner: SeatId) -> CreateWorkInput {
    CreateWorkInput {
        task,
        scope: Scope::of_project(project),
        title: "Work".into(),
        outcome: "Outcome".into(),
        done_condition: Some("Done".into()),
        owner,
        input: work_input(),
    }
}

fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> TaskId {
    let task = TaskId::new();
    store.create_work(work(project, task, owner)).unwrap();
    task
}

fn new_run(target: RunTarget, seat: SeatId) -> NewRun {
    NewRun {
        id: RunId::new(),
        target,
        seat,
        route_id: "route".into(),
        model: "model".into(),
    }
}

/// Starts `run` for `seat` on `target` with the fixture route and model.
fn begin_run(store: &Store, run: RunId, target: RunTarget, seat: SeatId) {
    store
        .begin_run(&NewRun {
            id: run,
            ..new_run(target, seat)
        })
        .unwrap();
}

/// Starts a run on new work owned by `owner`.
fn start_work(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, RunId) {
    let task = create_work(store, project, owner);
    let run = RunId::new();
    begin_run(store, run, RunTarget::Project { project, task }, owner);
    (task, run)
}

fn pending_message(seat: SeatId, from_seat: SeatId, text: &str) -> PendingMessage {
    PendingMessage {
        id: MessageId::new(),
        seat,
        work: None,
        from_seat,
        text: text.into(),
        display_text: None,
        created_at: Timestamp::now(),
        user_message: None,
    }
}

fn go_away(store: &Store) -> hull_core::AwayIntervalId {
    let interval = hull_core::AwayIntervalId::new();
    store
        .set_presence(hull_core::SetPresenceInput {
            actor: Actor::User,
            expected_revision: store.away_policy().unwrap().revision,
            mode: hull_core::PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    interval
}

fn decision_request(
    scope: DecisionScope,
    requester: SeatId,
    task: Option<TaskId>,
) -> DecisionRequest {
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope,
        created_at: Timestamp::now(),
        origin: DecisionOrigin { task, requester },
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Which option should we use?".into(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::Choose,
            label: "Use the proposed option".into(),
            constraints: Vec::new(),
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

fn manual_answer(
    decision: DecisionId,
    option: DecisionOptionId,
    continuation_wake: Option<WakeId>,
) -> AnswerDecisionInput {
    AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            command: CommandId::new(),
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Use the proposed option".into()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake,
    }
}

/// Appends an assistant tool call to `run` and returns it as a decision source.
fn append_call(store: &Store, run: RunId, call: ToolCall) -> DecisionSource {
    let id = call.id();
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(call)],
    );
    store
        .append_transcript(run, AttemptId::FIRST, &message)
        .unwrap();
    DecisionSource::ToolCall {
        run,
        attempt: AttemptId::FIRST,
        assistant_message: message.id(),
        call: id,
    }
}

/// The `ask_user` call that raises `decision`.
fn ask_user(store: &Store, run: RunId, decision: DecisionId) -> DecisionSource {
    let call = ToolCallId::from_uuid(decision.as_uuid());
    let call = ToolCall::new(call, "project.ask_user", serde_json::json!({})).unwrap();
    append_call(store, run, call)
}

fn append_success(store: &Store, run: RunId, call: ToolCallId) {
    let result = ToolResult::new(call, ToolOutcome::Success { content: vec![] });
    let message = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(result)],
    );
    store
        .append_transcript(run, AttemptId::FIRST, &message)
        .unwrap();
}

/// The same source claimed for a later attempt than the one that recorded it.
fn later_attempt(mut source: DecisionSource) -> DecisionSource {
    let DecisionSource::ToolCall { attempt, .. } = &mut source else {
        panic!("tool call source")
    };
    *attempt = attempt.next().unwrap();
    source
}

fn decision_record(store: &Store, project: ProjectId, decision: DecisionId) -> DecisionRecord {
    let scope = DecisionReadScope::new(std::slice::from_ref(&project), false, Some(project));
    store.get_decision(scope, decision).unwrap()
}

/// Admits `run` as the continuation that answers `wake`.
fn admit_wake(store: &Store, run: &NewRun, wake: &WakeIntent) -> Result<(), StoreError> {
    let context = wake.continuation_context.as_deref().unwrap();
    let message = Message::from_text(
        Role::User,
        format!(
            "The user answered your earlier question for this task. Use this structured response to continue the same work:\n{context}"
        ),
    );
    store
        .admit_generate(
            run,
            hull_store::GenerateAdmissionOptions {
                wake: Some((wake.id, Some(context))),
                initial_user_turn: Some(&message),
                ..Default::default()
            },
        )
        .map(drop)
}

fn project_free_lead_fixture() -> (TempDir, Store, rusqlite::Connection, ProjectId, SeatId) {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store, directory.path());
    let database = sql(&directory);
    let lead = SeatId::new();
    database
        .execute(
            "UPDATE seats SET id=?1 WHERE project_id IS NULL AND role='lead'",
            [lead.to_string()],
        )
        .unwrap();
    let saved: String = database
        .query_row(
            "SELECT id FROM seats WHERE project_id IS NULL AND role='lead'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, lead.to_string());
    (directory, store, database, project, lead)
}

#[test]
fn project_free_lead_identity_controls_run_ownership() {
    let (_directory, store, _database, _project, lead) = project_free_lead_fixture();
    let run = new_run(RunTarget::Host, lead);
    store.begin_run(&run).unwrap();
    store
        .finish_run(run.id, hull_core::RunState::Completed, lead, None)
        .unwrap();
    assert!(matches!(
        store.begin_run(&new_run(RunTarget::Host, SeatId::new())),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
}

#[test]
fn project_free_lead_is_unique_without_a_reserved_id() {
    let (_directory, store, database, project, _lead) = project_free_lead_fixture();
    let insert = "INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,?2,'Seat',?3,'2026-01-01T00:00:00Z')";
    assert!(
        database
            .execute(
                insert,
                rusqlite::params![SeatId::new().to_string(), Option::<String>::None, "lead"]
            )
            .is_err()
    );
    let worker = SeatId::new();
    database
        .execute(
            insert,
            rusqlite::params![worker.to_string(), Option::<String>::None, "worker"],
        )
        .unwrap();
    let worker_run = new_run(RunTarget::Host, worker);
    store.begin_run(&worker_run).unwrap();
    store
        .finish_run(worker_run.id, hull_core::RunState::Completed, worker, None)
        .unwrap();
    database
        .execute(
            insert,
            rusqlite::params![SeatId::new().to_string(), project.to_string(), "lead"],
        )
        .unwrap();
}

#[test]
fn opening_an_unrecognized_database_keeps_its_contents() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE unrelated(value TEXT); INSERT INTO unrelated VALUES('keep me');",
        )
        .unwrap();
    drop(connection);
    match Store::open(&path) {
        Ok(store) => {
            let backup_name = store
                .moved_aside_as()
                .expect("moving unknown data must be reported");
            let backup = rusqlite::Connection::open(directory.path().join(backup_name)).unwrap();
            let value: String = backup
                .query_row("SELECT value FROM unrelated", [], |row| row.get(0))
                .unwrap();
            assert_eq!(value, "keep me");
        }
        Err(_) => {
            let original = rusqlite::Connection::open(&path).unwrap();
            let value: String = original
                .query_row("SELECT value FROM unrelated", [], |row| row.get(0))
                .unwrap();
            assert_eq!(value, "keep me");
        }
    }
}

#[test]
fn previous_schema_is_moved_aside_and_reported_without_losing_data() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let store = Store::open(&path).unwrap();
    store
        .create_project(project, "Preserved", std::path::Path::new("/project"))
        .unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch("CREATE TABLE events(payload TEXT NOT NULL)")
        .unwrap();
    connection
        .execute(
            "INSERT INTO events(payload) VALUES(json_object('scope', json_object('project', ?1)))",
            [project.to_string()],
        )
        .unwrap();
    connection.pragma_update(None, "user_version", 77).unwrap();
    drop(connection);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.moved_aside_as(), Some("hull.sqlite3.v77.bak"));
    assert!(reopened.list_projects(0, 10).unwrap().projects.is_empty());
    drop(reopened);
    let version: i64 = sql(&directory)
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, hull_store::CURRENT_SCHEMA_VERSION);
    let backup = rusqlite::Connection::open(directory.path().join("hull.sqlite3.v77.bak")).unwrap();
    let preserved: String = backup
        .query_row(
            "SELECT name FROM projects WHERE id = ?1",
            [project.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(preserved, "Preserved");
    let old_scope_project: String = backup
        .query_row(
            "SELECT json_extract(payload, '$.scope.project') FROM events",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(old_scope_project, project.to_string());
}

#[test]
fn previous_backup_is_never_overwritten_by_another_reset() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let backup = directory.path().join("hull.sqlite3.v77.bak");
    let store = Store::open(&path).unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.pragma_update(None, "user_version", 77).unwrap();
    drop(connection);
    std::fs::write(&backup, b"existing backup").unwrap();

    assert!(Store::open(&path).is_err());
    assert_eq!(std::fs::read(&backup).unwrap(), b"existing backup");
    let connection = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 77);
}

#[test]
fn pending_messages_keep_chronological_order_across_fractional_precision_and_reopen() {
    let (directory, store, project, seat) = team();
    for (text, timestamp) in [
        ("later", "2026-11-11T00:00:00.1Z"),
        ("earlier", "2026-11-11T00:00:00Z"),
        ("between", "2026-11-11T00:00:00.000000001Z"),
    ] {
        let message = PendingMessage {
            created_at: Timestamp::from_utc(timestamp.parse().unwrap()).unwrap(),
            ..pending_message(seat, seat, text)
        };
        store.insert_pending_message(&message, None).unwrap();
    }
    drop(store);
    let messages = open_store(&directory)
        .pending_messages(Some(project))
        .unwrap();
    let order: Vec<_> = messages.iter().map(|row| row.text.as_str()).collect();
    assert_eq!(order, ["earlier", "between", "later"]);
}
