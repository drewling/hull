mod decisions;
mod project_chat;
mod task_result;

use hull_core::CreateWorkInput;
use hull_core::{
    Actor, AttemptId, BlockedWorkContext, CommandId, DecisionId, DecisionOption, DecisionOptionId,
    DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision,
    DecisionState, DecisionUrgency, ProjectId, RunId, RunState, Scope, SeatId, TaskId, Timestamp,
    WakeId,
};
use hull_store::{CreateDecisionForRunInput, CreateTaskWithInput, Store, StoreError};
use tempfile::TempDir;

use super::open_store;

fn create_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(project, "Replay project", std::path::Path::new("/project"))
        .unwrap();
    project
}

fn create_run(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, hull_store::NewRun) {
    let task = TaskId::new();
    super::ensure_test_seat(store, project, owner).unwrap();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Replay task".into(),
            outcome: "Complete the replay task".into(),
            done_condition: Some("The task is complete".into()),
            owner,
            input: crate::work_input(),
        })
        .unwrap();
    let run = hull_store::NewRun {
        id: RunId::new(),
        target: hull_core::RunTarget::Project { project, task },
        seat: owner,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    };
    (task, run)
}

fn start_attempt(store: &Store, project: ProjectId, owner: SeatId) -> (RunId, AttemptId) {
    let (run, attempt, _) = start_attempt_with_source(store, project, owner);
    (run, attempt)
}

fn start_attempt_with_source(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (RunId, AttemptId, TaskId) {
    let (task, context) = create_run(store, project, owner);
    let run = context.id;
    store.begin_run(&context).unwrap();
    let attempt = AttemptId::FIRST;
    (run, attempt, task)
}

#[test]
fn opening_schema_77_quarantines_unknown_hook_tool_calls_before_prompt_history() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    let (run, attempt) = start_attempt(&store, project, owner);
    store
        .append_transcript(
            run,
            attempt,
            &hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::Assistant,
                vec![hull_core::ContentBlock::ToolCall(
                    hull_core::ToolCall::new(
                        hull_core::ToolCallId::new(),
                        "hull_hook.PreToolUse",
                        serde_json::json!({"outcome": "unknown"}),
                    )
                    .unwrap(),
                )],
            ),
        )
        .unwrap();
    drop(store);

    let connection = rusqlite::Connection::open(&database).unwrap();
    connection.pragma_update(None, "user_version", 77).unwrap();
    drop(connection);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(reopened.moved_aside_as(), Some("hull.sqlite3.v77.bak"));
    assert!(reopened.transcripts_for_run(run).unwrap().is_empty());
    assert!(reopened.run_record(Some(project), run).unwrap().is_none());
    drop(reopened);

    let active = rusqlite::Connection::open(&database).unwrap();
    let active_version: i64 = active
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(active_version, hull_store::CURRENT_SCHEMA_VERSION);

    let backup = rusqlite::Connection::open(directory.path().join("hull.sqlite3.v77.bak")).unwrap();
    let preserved_message: String = backup
        .query_row(
            "SELECT message_json FROM transcripts WHERE run_id=?1",
            [run.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(preserved_message.contains("hull_hook.PreToolUse"));
}

fn run_decision_request(project: ProjectId, owner: SeatId, task: TaskId) -> DecisionRequest {
    let now = Timestamp::now();
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: hull_core::DecisionScope::Project(Scope::new(project, None, None).unwrap()),
        created_at: now,
        origin: DecisionOrigin {
            task: Some(task),
            requester: owner,
        },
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

fn authored(text: &str) -> Vec<hull_core::Message> {
    vec![hull_core::Message::from_text(hull_core::Role::User, text)]
}

#[test]
fn task_input_creation_persists_the_exact_messages() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    let task = TaskId::new();
    let input = authored("exact authored prompt");

    store
        .create_task_with_input(CreateTaskWithInput {
            project,
            task,
            title: "First line".into(),
            owner,
            input: input.clone(),
        })
        .unwrap();
    assert_eq!(
        store.task_input(project, task).unwrap(),
        Some(input.clone())
    );
    assert!(
        store
            .create_task_with_input(CreateTaskWithInput {
                project,
                task,
                title: "Different request".into(),
                owner,
                input: authored("different prompt"),
            })
            .is_err()
    );
    assert_eq!(
        store.task_input(project, task).unwrap(),
        Some(input.clone())
    );

    drop(store);
    let reopened = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    assert_eq!(reopened.task_input(project, task).unwrap(), Some(input));
}

#[test]
fn failed_task_input_creation_does_not_replace_existing_task_input() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    let task = TaskId::new();
    store
        .create_task(project, task, "Existing task", owner)
        .unwrap();

    assert!(
        store
            .create_task_with_input(CreateTaskWithInput {
                project,
                task,
                title: "Should roll back".into(),
                owner,
                input: authored("exact authored prompt"),
            })
            .is_err()
    );
    assert_eq!(store.task_input(project, task).unwrap(), None);
}

fn reject_decision_activity(directory: &TempDir) -> rusqlite::Connection {
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER reject_decision_activity BEFORE INSERT ON activity
         WHEN NEW.kind='decision_opened'
         BEGIN SELECT RAISE(ABORT, 'injected decision activity failure'); END;",
        )
        .unwrap();
    connection
}
