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

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("store should open")
}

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
        fence,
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
    store.begin_run(CommandId::new(), context).unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: revision,
                credential_ref: None,
            },
            fence,
        )
        .unwrap();
    (fence, run, attempt, task, source_item)
}

fn run_decision_request(
    project: ProjectId,
    owner: SeatId,
    fence: OwnerFence,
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
            requester_generation: fence.generation,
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
    fence: OwnerFence,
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
        fence,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        )],
    );
    store.begin_run(CommandId::new(), context.clone()).unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: context.sources[0].clone(),
                credential_ref: None,
            },
            fence,
        )
        .unwrap();
    (run, attempt, task, source_item)
}

pub(super) fn loop_stop_input(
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
                requester_generation: fence.generation,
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

#[path = "transaction_replay/decision_retry.rs"]
mod decision_retry;
#[path = "transaction_replay/generate_admission.rs"]
mod generate_admission;
#[path = "transaction_replay/loop_stop.rs"]
mod loop_stop;
#[path = "transaction_replay/run_bound_decision.rs"]
mod run_bound_decision;
#[path = "transaction_replay/task_input.rs"]
mod task_input;
