#[path = "transaction_replay/decisions.rs"]
mod decisions;

use hull_core::{
    Actor, ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState, BlockedWorkContext,
    CommandId, ContentHash, DecisionHopState, DecisionId, DecisionOption, DecisionOptionId,
    DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, EventCursor, MissionId, OwnerFence,
    ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, RunStopReason, Scope,
    SeatId, SourceRevision, TaskId, Timestamp, WakeId,
};
use hull_store::{
    CancelDecisionInput, CreateDecisionForRunInput, CreateTaskWithInput, CreateWorkInput,
    DecisionInboxFilter, GeneratePayloadHashV1, HumanControlLease, StopRunWithDecisionInput, Store,
    StoreError,
};
use std::sync::{Arc, Barrier};
use tempfile::TempDir;

use super::open_store;

fn create_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Replay project")
        .unwrap();
    project
}

fn release_owner(store: &Store, project: ProjectId, fence: OwnerFence, holder: &str) {
    store.release_owner(project, fence, holder).unwrap();
}

fn create_run(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (TaskId, QueueItemId, OwnerFence, RunContext) {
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
    let fence = store
        .acquire_owner(
            project,
            owner,
            "replay-test-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap()
        .fence;
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        owner,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        )],
    );
    (task, source_item, fence, context)
}

fn start_attempt(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (OwnerFence, RunId, AttemptId) {
    let (fence, run, attempt, _, _) = start_attempt_with_source(store, project, owner);
    (fence, run, attempt)
}

fn start_attempt_with_source(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (OwnerFence, RunId, AttemptId, TaskId, QueueItemId) {
    let (task, source_item, fence, context) = create_run(store, project, owner);
    let run = context.run;
    let revision = context.sources[0].clone();
    store.begin_run(context).unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: revision,
                credential_ref: None,
            },
            None,
        )
        .unwrap();
    (fence, run, attempt, task, source_item)
}

fn run_decision_request(
    project: ProjectId,
    owner: SeatId,
    _fence: OwnerFence,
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
            count: 0,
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
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

fn start_attempt_with_existing_fence(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
    _fence: OwnerFence,
) -> (RunId, AttemptId, TaskId, QueueItemId) {
    let task = TaskId::new();
    let source_item = QueueItemId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Second replay task".into(),
            outcome: "Complete the second replay task".into(),
            done_condition: "The second task is complete".into(),
            first_obligation: source_item,
            owner,
            source_revision: None,
        })
        .unwrap();
    let run = RunId::new();
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        owner,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        )],
    );
    store.begin_run(context.clone()).unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: context.sources[0].clone(),
                credential_ref: None,
            },
            None,
        )
        .unwrap();
    (run, attempt, task, source_item)
}

#[test]
fn task_input_creation_is_atomic_and_replay_binds_the_exact_artifact() {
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

    let receipt = store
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
    assert_eq!(
        store
            .create_task_with_input(CreateTaskWithInput {
                command_id: command,
                project,
                task,
                title: "First line".into(),
                queue_item: Some(queue_item),
                owner,
                input: input.clone(),
            },)
            .unwrap(),
        receipt,
        "an exact command replay returns the original task and queue receipt"
    );

    let mut changed_input = input;
    changed_input.content_hash = ContentHash::sha256(b"changed prompt bytes");
    assert!(matches!(
        store.create_task_with_input(CreateTaskWithInput {
            command_id: command,
            project,
            task,
            title: "First line".into(),
            queue_item: Some(queue_item),
            owner,
            input: changed_input,
        },),
        Err(StoreError::CommandPayloadConflict)
    ));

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

fn loop_stop_input(
    project: ProjectId,
    owner: SeatId,
    fence: OwnerFence,
    run: RunId,
    attempt: AttemptId,
) -> StopRunWithDecisionInput {
    let now = Timestamp::now();
    StopRunWithDecisionInput {
        command_id: CommandId::new(),
        run,
        attempt,
        reason: RunStopReason::LoopDetected,
        fence,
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
                count: 0,
                items: Vec::new(),
                summary: String::new(),
            },
            question_kind: DecisionQuestionKind::Choose,
            question: "The run stopped after repeating a blocked tool call. Acknowledging does not resume it.".to_owned(),
            response_options: vec![DecisionOption {
                id: DecisionOptionId::new(),
                response: DecisionResponseKind::Choose,
                label: "I reviewed this stop".to_owned(),
                constraints: Vec::new(),
                action: None,
            }],
            evidence: Vec::new(),
            proposal: None,
            review_links: Vec::new(),
        },
    }
}

#[test]
fn loop_stop_atomically_interrupts_run_and_replays_one_user_inbox_item() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt) = start_attempt(&store, project, owner);
    let input = loop_stop_input(project, owner, fence, run, attempt);
    let command_id = input.command_id;

    let mut mismatched_scope = input.clone();
    mismatched_scope.decision.scope = Scope::new(project, Some(MissionId::new()), None).unwrap();
    assert!(matches!(
        store.stop_run_with_decision(mismatched_scope),
        Err(StoreError::InvalidDecisionState)
    ));

    store.stop_run_with_decision(input.clone()).unwrap();
    store.stop_run_with_decision(input.clone()).unwrap();

    let link = store
        .interrupted_run_for_decision(project, input.decision.id)
        .unwrap()
        .expect("the stop decision should resolve to its interrupted run");
    assert_eq!(link.run, run);
    assert_eq!(link.attempt, attempt);
    assert_eq!(link.reason, RunStopReason::LoopDetected);
    assert_eq!(link.command_id, command_id);
    assert!(
        store
            .interrupted_run_for_decision(project, DecisionId::new())
            .unwrap()
            .is_none()
    );

    let snapshot = store
        .generation_retry_snapshot(project, run, attempt)
        .unwrap();
    assert_eq!(snapshot.run.unwrap().state, RunState::Interrupted);
    assert_eq!(
        snapshot.requested_attempt.unwrap().state,
        AttemptState::Interrupted
    );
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
                    reason: RunStopReason::LoopDetected,
                    ..
                } if *event_run == run
            ))
            .count(),
        1
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One transaction scenario checks concurrent replay, durable finalization, and the next owner generation."
)]
fn generate_admission_replay_is_atomic_and_does_not_advance_owner_generation() {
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
            "Generate admission",
            QueueItemId::new(),
            owner,
        )
        .unwrap();
    let command = CommandId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let payload = GeneratePayloadHashV1(ContentHash::sha256(b"canonical generate v1"));
    let scope = Scope::new(project, None, None).unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"route source"),
    );
    let expires_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60));
    let barrier = Arc::new(Barrier::new(3));

    let spawn_admission = |store: Store, barrier: Arc<Barrier>| {
        let source = source.clone();
        let payload = payload.clone();
        std::thread::spawn(move || {
            barrier.wait();
            store.admit_generate(
                command,
                &payload,
                run,
                attempt,
                task,
                &scope,
                vec![source],
                owner,
                "runtime-generate",
                expires_at,
            )
        })
    };
    let first_worker = spawn_admission(store.clone(), barrier.clone());
    let second_worker = spawn_admission(store.clone(), barrier.clone());
    barrier.wait();
    let first = first_worker.join().unwrap().unwrap();
    let second = second_worker.join().unwrap().unwrap();

    assert_ne!(first.newly_admitted, second.newly_admitted);
    assert_eq!(first.receipt, second.receipt);
    assert_eq!(first.context, second.context);
    let cursor_after_admission = store.snapshot(project).unwrap().cursor;
    let duplicate = store
        .admit_generate(
            command,
            &payload,
            run,
            attempt,
            task,
            &Scope::new(project, None, None).unwrap(),
            vec![source.clone()],
            owner,
            "runtime-generate",
            expires_at,
        )
        .unwrap();
    assert!(!duplicate.newly_admitted);
    assert_eq!(duplicate.receipt, first.receipt);
    assert_eq!(duplicate.context.owner, first.context.owner);
    let first_fence = store
        .startup_snapshot(project, 100)
        .unwrap()
        .owners
        .into_iter()
        .find(|lease| lease.fence.seat == owner)
        .unwrap()
        .fence;
    assert_eq!(
        store.snapshot(project).unwrap().cursor,
        cursor_after_admission
    );

    store
        .start_attempt(
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: source.clone(),
                credential_ref: None,
            },
            None,
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Failed,
            first_fence,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run, RunState::Failed, first_fence)
        .unwrap();
    release_owner(&store, project, first_fence, "runtime-generate");

    let next = store
        .admit_generate(
            CommandId::new(),
            &GeneratePayloadHashV1(ContentHash::sha256(b"next generate v1")),
            RunId::new(),
            AttemptId::new(),
            task,
            &Scope::new(project, None, None).unwrap(),
            vec![source],
            owner,
            "runtime-next",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap();
    assert!(next.newly_admitted);
    let next_fence = store
        .startup_snapshot(project, 100)
        .unwrap()
        .owners
        .into_iter()
        .find(|lease| lease.fence.seat == owner)
        .unwrap()
        .fence;
    assert!(next_fence.generation.get() > first_fence.generation.get());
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
    let attempt = AttemptId::new();
    let scope = Scope::new(project, None, None).unwrap();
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
    let admitted = store
        .admit_seat_message_generate(
            command,
            &GeneratePayloadHashV1(ContentHash::sha256(b"seat message payload")),
            run,
            attempt,
            task,
            &scope,
            vec![source],
            owner,
            "runtime-seat-message",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            &initial_user_turn,
        )
        .unwrap();

    let transcripts = store.transcripts_for_run(run).unwrap();
    assert_eq!(transcripts.len(), 1);
    assert_eq!(transcripts[0].sequence, 1);
    assert_eq!(transcripts[0].message, initial_user_turn);
    assert!(
        admitted.receipt.last_cursor.unwrap().get() > admitted.receipt.first_cursor.unwrap().get()
    );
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
