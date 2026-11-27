mod decisions;
mod project_chat;
mod task_result;

use hull_core::CreateWorkInput;
use hull_core::{
    Actor, ArtifactRef, AttemptId, BlockedWorkContext, CommandId, ContentHash, DecisionHopState,
    DecisionId, DecisionInboxFilter, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, MissionId, ProjectId, ProjectRelativePath,
    RunId, RunState, Scope, SeatId, TaskId, Timestamp, WakeId,
};
use hull_store::{
    CreateDecisionForRunInput, CreateTaskWithInput, StopRunWithDecisionInput, Store, StoreError,
};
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
            done_condition: "The task is complete".into(),
            owner,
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
        route: vec![DecisionRouteHop {
            holder: Actor::User,
            entered_at: now,
            state: DecisionHopState::Current,
        }],
        current_hop: Some(0),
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

#[test]
fn task_input_creation_persists_the_exact_artifact() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    let task = TaskId::new();
    let input = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .unwrap(),
        content_hash: ContentHash::sha256(b"exact authored prompt bytes"),
        media_type: Some("application/json".into()),
        integrity_commitment: None,
    };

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
        store.task_execution_input(project, task).unwrap(),
        Some(input.clone())
    );
    let different_input = ArtifactRef {
        content_hash: ContentHash::sha256(b"different prompt bytes"),
        ..input.clone()
    };
    assert!(
        store
            .create_task_with_input(CreateTaskWithInput {
                project,
                task,
                title: "Different request".into(),
                owner,
                input: different_input,
            })
            .is_err()
    );
    assert_eq!(
        store.task_execution_input(project, task).unwrap(),
        Some(input)
    );

    drop(store);
    let reopened = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    assert_eq!(
        reopened.task_execution_input(project, task).unwrap(),
        Some(ArtifactRef {
            path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
                .unwrap(),
            content_hash: ContentHash::sha256(b"exact authored prompt bytes"),
            media_type: Some("application/json".into()),
            integrity_commitment: None,
        })
    );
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
    let input = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .unwrap(),
        content_hash: ContentHash::sha256(b"exact authored prompt bytes"),
        media_type: Some("application/json".into()),
        integrity_commitment: None,
    };

    assert!(
        store
            .create_task_with_input(CreateTaskWithInput {
                project,
                task,
                title: "Should roll back".into(),
                owner,
                input,
            },)
            .is_err()
    );
    assert_eq!(store.task_execution_input(project, task).unwrap(), None);
}

fn max_turns_stop_input(
    project: ProjectId,
    owner: SeatId,
    run: RunId,
    attempt: AttemptId,
) -> StopRunWithDecisionInput {
    let now = Timestamp::now();
    StopRunWithDecisionInput {
        run,
        attempt,
        owner,
        decision: DecisionRequest {
            id: DecisionId::new(),
            revision: DecisionRevision::FIRST,
            scope: hull_core::DecisionScope::Project(Scope::new(project, None, None).unwrap()),
            created_at: now,
            origin: DecisionOrigin {
                task: None,
                requester: owner,
            },
            route: vec![DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Current,
            }],
            current_hop: Some(0),
            state: DecisionState::Open,
            urgency: DecisionUrgency::Urgent,
            blocked: BlockedWorkContext {
                items: Vec::new(),
                summary: String::new(),
            },
            question_kind: DecisionQuestionKind::Choose,
            question: "The seat is stuck after reaching its unattended turn limit. The run is interrupted. Review the transcript and provide guidance in a new turn.".to_owned(),
            response_options: vec![DecisionOption {
                id: DecisionOptionId::new(),
                response: DecisionResponseKind::Choose,
                label: "I reviewed this stop".to_owned(),
                constraints: Vec::new(),
            }],
            evidence: Vec::new(),
            proposal: None,
            review_links: Vec::new(),
        },
    }
}

#[test]
fn max_turns_stop_atomically_interrupts_run_and_creates_one_user_inbox_item() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (run, attempt) = start_attempt(&store, project, owner);
    let input = max_turns_stop_input(project, owner, run, attempt);

    let mut extra_route = input.clone();
    extra_route
        .decision
        .route
        .push(extra_route.decision.route[0]);
    assert!(matches!(
        store.stop_run_with_decision(extra_route),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::InvalidState
        ))
    ));

    let mut mismatched_scope = input.clone();
    mismatched_scope.decision.scope = hull_core::DecisionScope::Project(
        Scope::new(project, Some(MissionId::new()), None).unwrap(),
    );
    assert!(matches!(
        store.stop_run_with_decision(mismatched_scope),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::InvalidState
        ))
    ));

    let connection = reject_decision_activity(&directory);
    assert!(matches!(
        store.stop_run_with_decision(input.clone()),
        Err(StoreError::Persistence(
            hull_store::PersistenceError::Sqlite(_)
        ))
    ));
    assert_eq!(
        store.run_record(Some(project), run).unwrap().unwrap().state,
        RunState::Running
    );
    assert!(matches!(
        store.get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            input.decision.id
        ),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotFound
        ))
    ));
    connection
        .execute_batch("DROP TRIGGER reject_decision_activity")
        .unwrap();
    store.stop_run_with_decision(input.clone()).unwrap();

    let record = store.run_record(Some(project), run).unwrap().unwrap();
    assert_eq!(record.state, RunState::Interrupted);
    assert_eq!(record.attempt, attempt);
    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            false,
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    assert_eq!(inbox.decisions[0].request.id, input.decision.id);
    assert!(matches!(
        store.stop_run_with_decision(input),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::AlreadyExists
        ))
    ));
    assert_eq!(
        store
            .run_record(Some(project), run)
            .unwrap()
            .unwrap()
            .attempt,
        attempt
    );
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

#[test]
fn seat_message_admission_commits_initial_transcript_with_run() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let task = TaskId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    store
        .create_task(project, task, "Seat message admission", owner)
        .unwrap();

    let run = RunId::new();
    let initial_user_turn = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: "initial user turn".to_owned(),
        }],
    );
    store
        .admit_generate(
            &hull_store::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat: owner,
                route_id: "route".to_owned(),
                model: "model".to_owned(),
            },
            hull_store::GenerateAdmissionOptions {
                selection: None,
                wake: None,
                initial_user_turn: Some(&initial_user_turn),
                pending_message: None,
            },
        )
        .unwrap();

    let transcripts = store.transcripts_for_run(run).unwrap();
    assert_eq!(transcripts.len(), 1);
    assert_eq!(transcripts[0].sequence, 1);
    assert_eq!(transcripts[0].message, initial_user_turn);
    let record = store.run_record(Some(project), run).unwrap().unwrap();
    assert_eq!(record.state, RunState::Running);
    assert_eq!(record.context.owner, owner);
}
