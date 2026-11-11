mod decisions;

use hull_core::{
    Actor, ArtifactRef, AttemptId, BlockedWorkContext, CommandId, ContentHash, DecisionHopState,
    DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionRevision, DecisionRouteHop, DecisionState,
    DecisionUrgency, EventCursor, MissionId, ProjectId, ProjectRelativePath, QueueItemId, RunId,
    RunState, RunStopReason, Scope, SeatId, SourceRevision, TaskId, Timestamp, WakeId,
};
use hull_store::{
    CancelDecisionInput, CreateDecisionForRunInput, CreateTaskWithInput, CreateWorkInput,
    DecisionInboxFilter, StopRunWithDecisionInput, Store, StoreError,
};
use tempfile::TempDir;

use super::open_store;

fn create_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Replay project",
            std::path::Path::new("/project"),
        )
        .unwrap();
    project
}

fn create_run(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (TaskId, QueueItemId, hull_store::NewRun) {
    let task = TaskId::new();
    let source_item = QueueItemId::new();
    super::ensure_test_seat(store, project, owner).unwrap();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Replay task".into(),
            outcome: "Complete the replay task".into(),
            done_condition: "The task is complete".into(),
            first_obligation: source_item,
            owner,
            source_revision: None,
        })
        .unwrap();
    let run = hull_store::NewRun {
        id: RunId::new(),
        target: hull_core::RunTarget::Project { project, task },
        seat: owner,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    };
    (task, source_item, run)
}

fn start_attempt(store: &Store, project: ProjectId, owner: SeatId) -> (RunId, AttemptId) {
    let (run, attempt, _, _) = start_attempt_with_source(store, project, owner);
    (run, attempt)
}

fn start_attempt_with_source(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (RunId, AttemptId, TaskId, QueueItemId) {
    let (task, source_item, context) = create_run(store, project, owner);
    let run = context.id;
    store.begin_run(&context).unwrap();
    let attempt = AttemptId::FIRST;
    (run, attempt, task, source_item)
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
            hull_core::Message::new(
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
    assert_eq!(active_version, 78);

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

fn run_decision_request(
    project: ProjectId,
    owner: SeatId,
    task: TaskId,
    source_item: QueueItemId,
) -> DecisionRequest {
    let now = Timestamp::now();
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at: now,
        origin: DecisionOrigin {
            task: Some(task),
            obligation: Some(source_item),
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
    let queue_item = QueueItemId::new();
    let command = CommandId::new();
    let input = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .unwrap(),
        content_hash: ContentHash::sha256(b"exact authored prompt bytes"),
        media_type: Some("application/json".into()),
    };

    store
        .create_task_with_input(CreateTaskWithInput {
            command_id: command,
            project,
            task,
            title: "First line".into(),
            queue_item: Some(queue_item),
            owner,
            input: input.clone(),
        })
        .unwrap();
    assert_eq!(
        store.task_execution_input(project, task).unwrap(),
        Some(input.clone())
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
        })
    );
}

#[test]
fn failed_task_input_creation_leaves_no_partial_task() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    let occupied_queue_item = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            TaskId::new(),
            "Existing task",
            occupied_queue_item,
            owner,
        )
        .unwrap();
    let task = TaskId::new();
    let input = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .unwrap(),
        content_hash: ContentHash::sha256(b"exact authored prompt bytes"),
        media_type: Some("application/json".into()),
    };

    assert!(
        store
            .create_task_with_input(CreateTaskWithInput {
                command_id: CommandId::new(),
                project,
                task,
                title: "Should roll back".into(),
                queue_item: Some(occupied_queue_item),
                owner,
                input,
            },)
            .is_err()
    );
    assert!(matches!(
        store.task_execution_input(project, task),
        Err(StoreError::TaskNotFound)
    ));
}

fn max_turns_stop_input(
    project: ProjectId,
    owner: SeatId,
    run: RunId,
    attempt: AttemptId,
) -> StopRunWithDecisionInput {
    let now = Timestamp::now();
    StopRunWithDecisionInput {
        command_id: CommandId::new(),
        run,
        attempt,
        reason: RunStopReason::MaxTurns,
        owner,
        decision: DecisionRequest {
            id: DecisionId::new(),
            revision: DecisionRevision::FIRST,
            scope: Scope::new(project, None, None).unwrap(),
            created_at: now,
            origin: DecisionOrigin {
                task: None,
                obligation: None,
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
    let command_id = input.command_id;

    let mut mismatched_scope = input.clone();
    mismatched_scope.decision.scope = Scope::new(project, Some(MissionId::new()), None).unwrap();
    assert!(matches!(
        store.stop_run_with_decision(mismatched_scope),
        Err(StoreError::InvalidDecisionState)
    ));

    store.stop_run_with_decision(input.clone()).unwrap();

    let link = store
        .interrupted_run_for_decision(project, input.decision.id)
        .unwrap()
        .expect("the stop decision should resolve to its interrupted run");
    assert_eq!(link.run, run);
    assert_eq!(link.attempt, attempt);
    assert_eq!(link.reason, RunStopReason::MaxTurns);
    assert_eq!(link.command_id, command_id);
    assert!(
        store
            .interrupted_run_for_decision(project, DecisionId::new())
            .unwrap()
            .is_none()
    );

    let record = store.run_record(Some(project), run).unwrap().unwrap();
    assert_eq!(record.state, RunState::Interrupted);
    assert_eq!(record.attempt, attempt);
    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    assert_eq!(inbox.decisions[0].request.id, input.decision.id);
    let events = store
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap()
        .events;
    assert!(events.iter().any(|event| {
        event.cursor == link.decision_created_cursor
            && matches!(
                &event.event,
                hull_core::DomainEvent::DecisionCreated { snapshot }
                    if snapshot.request.id == input.decision.id
            )
    }));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                &event.event,
                hull_core::DomainEvent::RunStopRecorded {
                    run: event_run,
                    reason: RunStopReason::MaxTurns,
                    ..
                } if *event_run == run
            ))
            .count(),
        1
    );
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
        .create_task(
            CommandId::new(),
            project,
            task,
            "Seat message admission",
            QueueItemId::new(),
            owner,
        )
        .unwrap();

    let command = CommandId::new();
    let run = RunId::new();
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"route source"),
    );
    let initial_user_turn = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: "initial user turn".to_owned(),
        }],
    );
    store
        .admit_generate(
            command,
            &hull_store::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat: owner,
                route_id: "route".to_owned(),
                model: "model".to_owned(),
            },
            &[source],
            hull_store::GenerateAdmissionOptions {
                selection: None,
                wake: None,
                initial_user_turn: Some(&initial_user_turn),
            },
        )
        .unwrap();

    let transcripts = store.transcripts_for_run(run).unwrap();
    assert_eq!(transcripts.len(), 1);
    assert_eq!(transcripts[0].sequence, 1);
    assert_eq!(transcripts[0].message, initial_user_turn);
    let events = store
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::TranscriptCommitted {
            run: event_run,
            message,
            sequence: 1,
        } if *event_run == run && message == &initial_user_turn
    )));
}
