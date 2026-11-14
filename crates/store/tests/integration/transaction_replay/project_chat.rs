use super::run_decision_request;
use hull_core::{
    Actor, AnswerOrigin, AttemptId, CommandId, ContentBlock, DecisionAnswer, DecisionId,
    DecisionResponsePayload, DecisionRevision, DecisionValue, Message, MessageId, ProjectId, Role,
    RunId, RunState, RunTarget, SeatId, TaskId, ToolCall, ToolCallId, WakeId, WakeTarget,
};
use hull_store::{
    AnswerDecisionInput, CreateDecisionForRunInput, GenerateAdmissionOptions, NewRun, Store,
    StoreError, WakeAdmissionTarget, WakeGenerateAdmission, WakeIntent,
};
use tempfile::TempDir;

struct ProjectChatFixture {
    directory: TempDir,
    store: Store,
    project: ProjectId,
    owner: SeatId,
    task: TaskId,
    source_run: RunId,
    decision: DecisionId,
    source_message: MessageId,
    wake: WakeIntent,
    context: String,
}

struct ProjectChatSetup {
    directory: TempDir,
    store: Store,
    project: ProjectId,
    owner: SeatId,
    task: TaskId,
    source_run: RunId,
}

struct ReopenProjectChat {
    directory: TempDir,
    project: ProjectId,
    owner: SeatId,
    task: TaskId,
    source_run: RunId,
    decision: DecisionId,
    wake: WakeId,
    context: String,
}

impl ProjectChatFixture {
    fn close(self) -> ReopenProjectChat {
        let Self {
            directory,
            store,
            project,
            owner,
            task,
            source_run,
            decision,
            wake,
            context,
            ..
        } = self;
        drop(store);
        ReopenProjectChat {
            directory,
            project,
            owner,
            task,
            source_run,
            decision,
            wake: wake.id,
            context,
        }
    }
}

struct AdmissionAttempt {
    run: NewRun,
    admission: WakeGenerateAdmission,
    message: Message,
}

struct AttemptSpec {
    target: RunTarget,
    seat: SeatId,
    wake_target: WakeAdmissionTarget,
    message: Message,
}

fn create_project(store: &Store, directory: &TempDir, name: &str) -> ProjectId {
    let project = ProjectId::new();
    let root = directory.path().join(format!("{name}-root"));
    std::fs::create_dir_all(&root).unwrap();
    store
        .create_project(CommandId::new(), project, name, &root)
        .unwrap();
    project
}

fn create_cancelled_task(
    store: &Store,
    database: &std::path::Path,
    project: ProjectId,
    owner: SeatId,
) -> TaskId {
    let task = TaskId::new();
    store
        .create_task(CommandId::new(), project, task, "Project chat", owner)
        .unwrap();
    let connection = rusqlite::Connection::open(database).unwrap();
    assert_eq!(
        connection
            .execute(
                "UPDATE tasks SET state='cancelled' WHERE id=?1 AND project_id=?2",
                rusqlite::params![task.to_string(), project.to_string()],
            )
            .unwrap(),
        1
    );
    task
}

fn append_ask_user_source(
    store: &Store,
    run: RunId,
    decision: DecisionId,
) -> (hull_core::DecisionSource, MessageId) {
    let assistant_message = MessageId::new();
    let call = ToolCallId::from_uuid(decision.as_uuid());
    let message = Message::new(
        assistant_message,
        Role::Assistant,
        vec![ContentBlock::ToolCall(
            ToolCall::new(call, "project.ask_user", serde_json::json!({})).unwrap(),
        )],
    );
    store
        .append_transcript(run, AttemptId::FIRST, &message)
        .unwrap();
    (
        hull_core::DecisionSource::ToolCall {
            run,
            attempt: AttemptId::FIRST,
            assistant_message,
            call,
        },
        assistant_message,
    )
}

fn project_chat_setup() -> ProjectChatSetup {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, &directory, "Project chat");
    let owner = SeatId::new();
    store
        .create_seat(CommandId::new(), project, owner, "Chat seat", "worker")
        .unwrap();
    let task = create_cancelled_task(&store, &database, project, owner);
    let source_run = RunId::new();
    store
        .begin_run(&NewRun {
            id: source_run,
            target: RunTarget::Project { project, task },
            seat: owner,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    assert_eq!(
        store
            .run_source_task(source_run, AttemptId::FIRST, owner)
            .unwrap(),
        None
    );
    ProjectChatSetup {
        directory,
        store,
        project,
        owner,
        task,
        source_run,
    }
}

fn create_project_chat_question(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
    task: TaskId,
    source_run: RunId,
) -> (DecisionId, MessageId, hull_core::DecisionOptionId) {
    let mut request = run_decision_request(project, owner, task);
    request.origin.task = None;
    let decision = request.id;
    let option = request.response_options[0].id;
    let (source, source_message) = append_ask_user_source(store, source_run, decision);
    store
        .create_decision_for_run(CreateDecisionForRunInput {
            command_id: CommandId::new(),
            source,
            actor: Actor::Seat(owner),
            owner,
            request,
        })
        .unwrap();
    (decision, source_message, option)
}

fn answer_project_chat_question(
    store: &Store,
    project: ProjectId,
    decision: DecisionId,
    option: hull_core::DecisionOptionId,
    wake_id: WakeId,
) -> (WakeIntent, String) {
    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            expected_revision: DecisionRevision::FIRST,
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
        continuation_wake: Some(wake_id),
    };
    store.answer_decision(answer.clone()).unwrap();
    store.answer_decision(answer).unwrap();
    let wakes = store.pending_wakes(project).unwrap();
    assert_eq!(wakes.len(), 1);
    let wake = wakes[0].clone();
    let context = wake.continuation_context.clone().unwrap();
    (wake, context)
}

fn project_chat_fixture() -> ProjectChatFixture {
    let setup = project_chat_setup();
    let (decision, source_message, option) = create_project_chat_question(
        &setup.store,
        setup.project,
        setup.owner,
        setup.task,
        setup.source_run,
    );
    let wake_id = WakeId::new();
    let (wake, context) =
        answer_project_chat_question(&setup.store, setup.project, decision, option, wake_id);
    ProjectChatFixture {
        directory: setup.directory,
        store: setup.store,
        project: setup.project,
        owner: setup.owner,
        task: setup.task,
        source_run: setup.source_run,
        decision,
        source_message,
        wake,
        context,
    }
}

fn finish_source(fixture: &ProjectChatFixture, state: RunState) {
    fixture
        .store
        .finish_run(fixture.source_run, state, fixture.owner, None)
        .unwrap();
}

fn continuation_message(context: &str, id: MessageId) -> Message {
    Message::new(
        id,
        Role::User,
        vec![ContentBlock::Text {
            text: format!(
                "The user answered your earlier question for this task. Use this structured response to continue the same work:\n{context}"
            ),
        }],
    )
}

fn attempt(fixture: &ProjectChatFixture, spec: AttemptSpec) -> AdmissionAttempt {
    AdmissionAttempt {
        run: NewRun {
            id: RunId::new(),
            target: spec.target,
            seat: spec.seat,
            route_id: "route".into(),
            model: "model".into(),
        },
        admission: WakeGenerateAdmission {
            wake: fixture.wake.id,
            target: spec.wake_target,
        },
        message: spec.message,
    }
}

fn valid_attempt(fixture: &ProjectChatFixture) -> AdmissionAttempt {
    attempt(
        fixture,
        AttemptSpec {
            target: RunTarget::Project {
                project: fixture.project,
                task: fixture.task,
            },
            seat: fixture.owner,
            wake_target: WakeAdmissionTarget::ProjectChat {
                source_run: fixture.source_run,
                context: fixture.context.clone(),
            },
            message: continuation_message(&fixture.context, MessageId::new()),
        },
    )
}

fn assert_rejected_atomically(fixture: &ProjectChatFixture, attempt: &AdmissionAttempt) {
    let pending_before = fixture.store.pending_wakes(fixture.project).unwrap();
    assert_eq!(pending_before, vec![fixture.wake.clone()]);
    assert!(matches!(
        fixture.store.admit_generate(
            CommandId::new(),
            &attempt.run,
            GenerateAdmissionOptions {
                wake: Some(&attempt.admission),
                initial_user_turn: Some(&attempt.message),
                ..Default::default()
            },
        ),
        Err(StoreError::WakeNotEligible)
    ));
    assert_eq!(
        fixture.store.pending_wakes(fixture.project).unwrap(),
        pending_before
    );
    let candidate_project = match &attempt.run.target {
        RunTarget::Project { project, .. } => *project,
        RunTarget::Host => fixture.project,
    };
    assert!(
        fixture
            .store
            .run_record(Some(candidate_project), attempt.run.id)
            .unwrap()
            .is_none()
    );
    assert!(
        fixture
            .store
            .transcripts_for_run(attempt.run.id)
            .unwrap()
            .is_empty()
    );
}

fn same_scope_source_run(fixture: &ProjectChatFixture) -> RunId {
    let run = NewRun {
        id: RunId::new(),
        target: RunTarget::Project {
            project: fixture.project,
            task: fixture.task,
        },
        seat: fixture.owner,
        route_id: "route".into(),
        model: "model".into(),
    };
    fixture.store.begin_run(&run).unwrap();
    fixture
        .store
        .finish_run(run.id, RunState::Completed, fixture.owner, None)
        .unwrap();
    run.id
}

fn assert_continuation_stopped(store: &Store, project: ProjectId, decision: DecisionId) {
    let record = store
        .get_decision(
            hull_store::DecisionReadScope::new(Actor::User, &[project], false, Some(project)),
            decision,
        )
        .unwrap();
    assert_eq!(
        record.continuation_stop,
        Some(hull_core::WakeStopReason::SourceInterrupted)
    );
}

#[test]
fn answered_source_less_project_question_creates_one_project_chat_wake() {
    let fixture = project_chat_fixture();
    assert_eq!(
        fixture.wake.target,
        WakeTarget::ProjectChat {
            project: fixture.project,
            source_run: fixture.source_run,
            seat: fixture.owner,
        }
    );
    assert_eq!(fixture.wake.decision, Some(fixture.decision));
    assert_eq!(fixture.wake.state, hull_store::WakeState::Pending);
    assert_eq!(fixture.wake.revision, 0);
    assert!(fixture.wake.continuation_context.is_some());
    assert_eq!(
        fixture.store.pending_wakes(fixture.project).unwrap(),
        vec![fixture.wake]
    );
}

#[test]
fn project_chat_admission_rejects_a_forged_source_atomically() {
    let fixture = project_chat_fixture();
    finish_source(&fixture, RunState::Completed);
    let wrong_source = same_scope_source_run(&fixture);
    assert_rejected_atomically(
        &fixture,
        &attempt(
            &fixture,
            AttemptSpec {
                target: RunTarget::Project {
                    project: fixture.project,
                    task: fixture.task,
                },
                seat: fixture.owner,
                wake_target: WakeAdmissionTarget::ProjectChat {
                    source_run: wrong_source,
                    context: fixture.context.clone(),
                },
                message: continuation_message(&fixture.context, MessageId::new()),
            },
        ),
    );
}

#[test]
fn project_chat_admission_rejects_a_forged_seat_atomically() {
    let fixture = project_chat_fixture();
    let wrong_seat = SeatId::new();
    fixture
        .store
        .create_seat(
            CommandId::new(),
            fixture.project,
            wrong_seat,
            "Other seat",
            "worker",
        )
        .unwrap();
    assert_rejected_atomically(
        &fixture,
        &attempt(
            &fixture,
            AttemptSpec {
                target: RunTarget::Project {
                    project: fixture.project,
                    task: fixture.task,
                },
                seat: wrong_seat,
                wake_target: WakeAdmissionTarget::ProjectChat {
                    source_run: fixture.source_run,
                    context: fixture.context.clone(),
                },
                message: continuation_message(&fixture.context, MessageId::new()),
            },
        ),
    );
}

#[test]
fn project_chat_admission_rejects_a_forged_project_atomically() {
    let fixture = project_chat_fixture();
    let other_project = create_project(&fixture.store, &fixture.directory, "Other project");
    let other_seat = SeatId::new();
    fixture
        .store
        .create_seat(
            CommandId::new(),
            other_project,
            other_seat,
            "Other seat",
            "worker",
        )
        .unwrap();
    let task = create_cancelled_task(
        &fixture.store,
        &fixture.directory.path().join("hull.sqlite3"),
        other_project,
        other_seat,
    );
    assert_rejected_atomically(
        &fixture,
        &attempt(
            &fixture,
            AttemptSpec {
                target: RunTarget::Project {
                    project: other_project,
                    task,
                },
                seat: other_seat,
                wake_target: WakeAdmissionTarget::ProjectChat {
                    source_run: fixture.source_run,
                    context: fixture.context.clone(),
                },
                message: continuation_message(&fixture.context, MessageId::new()),
            },
        ),
    );
}

#[test]
fn project_chat_admission_rejects_forged_context_atomically() {
    let fixture = project_chat_fixture();
    let forged_context = format!("{} forged", fixture.context);
    assert_rejected_atomically(
        &fixture,
        &attempt(
            &fixture,
            AttemptSpec {
                target: RunTarget::Project {
                    project: fixture.project,
                    task: fixture.task,
                },
                seat: fixture.owner,
                wake_target: WakeAdmissionTarget::ProjectChat {
                    source_run: fixture.source_run,
                    context: forged_context.clone(),
                },
                message: continuation_message(&forged_context, MessageId::new()),
            },
        ),
    );
}

#[test]
fn project_chat_admission_rejects_forged_or_reused_user_messages_atomically() {
    let fixture = project_chat_fixture();
    let valid_context = fixture.context.clone();
    let target = RunTarget::Project {
        project: fixture.project,
        task: fixture.task,
    };
    let admission = WakeAdmissionTarget::ProjectChat {
        source_run: fixture.source_run,
        context: valid_context.clone(),
    };
    assert_rejected_atomically(
        &fixture,
        &attempt(
            &fixture,
            AttemptSpec {
                target,
                seat: fixture.owner,
                wake_target: admission.clone(),
                message: continuation_message("forged message", MessageId::new()),
            },
        ),
    );
    assert_rejected_atomically(
        &fixture,
        &attempt(
            &fixture,
            AttemptSpec {
                target,
                seat: fixture.owner,
                wake_target: admission,
                message: continuation_message(&valid_context, fixture.source_message),
            },
        ),
    );
}

fn assert_replay_after_reopen(reopen: ReopenProjectChat) {
    let store = Store::open(reopen.directory.path().join("hull.sqlite3")).unwrap();
    let replay = NewRun {
        id: RunId::new(),
        target: RunTarget::Project {
            project: reopen.project,
            task: reopen.task,
        },
        seat: reopen.owner,
        route_id: "route".into(),
        model: "model".into(),
    };
    let message = continuation_message(&reopen.context, MessageId::new());
    let admission = WakeGenerateAdmission {
        wake: reopen.wake,
        target: WakeAdmissionTarget::ProjectChat {
            source_run: reopen.source_run,
            context: reopen.context,
        },
    };
    assert!(matches!(
        store.admit_generate(
            CommandId::new(),
            &replay,
            GenerateAdmissionOptions {
                wake: Some(&admission),
                initial_user_turn: Some(&message),
                ..Default::default()
            },
        ),
        Err(StoreError::WakeNotEligible)
    ));
    assert!(
        store
            .run_record(Some(reopen.project), replay.id)
            .unwrap()
            .is_none()
    );
    assert!(store.pending_wakes(reopen.project).unwrap().is_empty());
}

fn assert_stopped_after_reopen(reopen: &ReopenProjectChat) {
    let store = Store::open(reopen.directory.path().join("hull.sqlite3")).unwrap();
    let history = store.wake_history(reopen.project, 10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].state, hull_store::WakeState::Stopped);
    assert_eq!(
        history[0].stop_reason,
        Some(hull_core::WakeStopReason::SourceInterrupted)
    );
    assert!(store.pending_wakes(reopen.project).unwrap().is_empty());
    assert_continuation_stopped(&store, reopen.project, reopen.decision);
}

fn assert_stopped_wake_cannot_retry_or_replay(fixture: &ProjectChatFixture, stopped: &WakeIntent) {
    assert!(
        fixture
            .store
            .pending_wakes_due(fixture.project, hull_core::Timestamp::now(), 10)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        fixture.store.defer_wake(
            Some(fixture.project),
            stopped.id,
            fixture.owner,
            stopped.revision,
            hull_core::Timestamp::now(),
            hull_store::WakeFailure::Transient,
        ),
        Err(StoreError::WakeNotEligible)
    ));
    let replay = valid_attempt(fixture);
    assert!(matches!(
        fixture.store.admit_generate(
            CommandId::new(),
            &replay.run,
            GenerateAdmissionOptions {
                wake: Some(&replay.admission),
                initial_user_turn: Some(&replay.message),
                ..Default::default()
            },
        ),
        Err(StoreError::WakeNotEligible)
    ));
}

#[test]
fn project_chat_wake_is_admitted_once_and_replay_after_reopen_is_rejected() {
    let fixture = project_chat_fixture();
    finish_source(&fixture, RunState::Completed);
    let attempt = valid_attempt(&fixture);
    fixture
        .store
        .admit_generate(
            CommandId::new(),
            &attempt.run,
            GenerateAdmissionOptions {
                wake: Some(&attempt.admission),
                initial_user_turn: Some(&attempt.message),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        fixture
            .store
            .pending_wakes(fixture.project)
            .unwrap()
            .is_empty()
    );
    let delivered = fixture.store.wake_history(fixture.project, 10).unwrap();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].state, hull_store::WakeState::Delivered);
    assert_eq!(delivered[0].attempts, 1);
    assert_replay_after_reopen(fixture.close());
}

fn forged_stop_snapshots(fixture: &ProjectChatFixture) -> [WakeIntent; 4] {
    let forged_source =
        forged_project_chat_wake(&fixture.wake, fixture.project, RunId::new(), fixture.owner);
    let forged_project = forged_project_chat_wake(
        &fixture.wake,
        ProjectId::new(),
        fixture.source_run,
        fixture.owner,
    );
    let forged_seat = forged_project_chat_wake(
        &fixture.wake,
        fixture.project,
        fixture.source_run,
        SeatId::new(),
    );
    let mut forged_decision = fixture.wake.clone();
    forged_decision.decision = Some(DecisionId::new());
    [forged_source, forged_project, forged_seat, forged_decision]
}

fn forged_project_chat_wake(
    wake: &WakeIntent,
    project: ProjectId,
    source_run: RunId,
    seat: SeatId,
) -> WakeIntent {
    let mut forged = wake.clone();
    forged.target = WakeTarget::ProjectChat {
        project,
        source_run,
        seat,
    };
    forged
}

fn assert_forged_stop_snapshots_rejected(fixture: &ProjectChatFixture) {
    for wake in forged_stop_snapshots(fixture) {
        assert!(
            fixture
                .store
                .stop_interrupted_project_chat_wake(&wake)
                .is_err()
        );
    }
    assert_eq!(
        fixture.store.pending_wakes(fixture.project).unwrap(),
        vec![fixture.wake.clone()]
    );
}

#[test]
fn interrupted_project_chat_stop_rejects_forged_fields_and_wrong_source_states() {
    let running = project_chat_fixture();
    assert!(
        running
            .store
            .stop_interrupted_project_chat_wake(&running.wake)
            .is_err()
    );
    assert!(matches!(
        running.store.stop_wake(
            Some(running.project),
            running.wake.id,
            running.owner,
            running.wake.revision,
            hull_core::WakeStopReason::SourceInterrupted,
        ),
        Err(StoreError::WakeNotEligible)
    ));
    finish_source(&running, RunState::Completed);
    assert!(
        running
            .store
            .stop_interrupted_project_chat_wake(&running.wake)
            .is_err()
    );
    assert_eq!(
        running.store.pending_wakes(running.project).unwrap(),
        vec![running.wake]
    );

    let interrupted = project_chat_fixture();
    finish_source(&interrupted, RunState::Interrupted);
    assert_forged_stop_snapshots_rejected(&interrupted);
}

#[test]
fn source_interrupted_project_chat_stop_is_revision_fenced_terminal_and_survives_reopen() {
    let fixture = project_chat_fixture();
    finish_source(&fixture, RunState::Interrupted);
    let stale = fixture.wake.clone();
    fixture
        .store
        .defer_wake(
            Some(fixture.project),
            stale.id,
            fixture.owner,
            stale.revision,
            hull_core::Timestamp::now(),
            hull_store::WakeFailure::Transient,
        )
        .unwrap();
    assert!(
        fixture
            .store
            .stop_interrupted_project_chat_wake(&stale)
            .is_err()
    );
    let current = fixture.store.pending_wakes(fixture.project).unwrap()[0].clone();
    assert_eq!(current.revision, stale.revision + 1);
    fixture
        .store
        .stop_interrupted_project_chat_wake(&current)
        .unwrap();
    assert!(
        fixture
            .store
            .pending_wakes(fixture.project)
            .unwrap()
            .is_empty()
    );
    let stopped = fixture.store.wake_history(fixture.project, 10).unwrap()[0].clone();
    assert_eq!(stopped.state, hull_store::WakeState::Stopped);
    assert_eq!(
        stopped.stop_reason,
        Some(hull_core::WakeStopReason::SourceInterrupted)
    );
    assert_eq!(stopped.revision, current.revision + 1);
    assert_stopped_wake_cannot_retry_or_replay(&fixture, &stopped);
    assert_continuation_stopped(&fixture.store, fixture.project, fixture.decision);
    assert_stopped_after_reopen(&fixture.close());
}

#[test]
fn source_interrupted_project_chat_stop_accepts_failed_and_cancelled_sources() {
    for state in [RunState::Failed, RunState::Cancelled] {
        let fixture = project_chat_fixture();
        finish_source(&fixture, state);
        fixture
            .store
            .stop_interrupted_project_chat_wake(&fixture.wake)
            .unwrap();
        let stopped = fixture.store.wake_history(fixture.project, 10).unwrap();
        assert_eq!(stopped[0].state, hull_store::WakeState::Stopped);
        assert_eq!(
            stopped[0].stop_reason,
            Some(hull_core::WakeStopReason::SourceInterrupted)
        );
    }
}
