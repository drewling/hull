use hull_core::CreateWorkInput;
use hull_core::{
    Actor, AnswerOrigin, ArtifactRef, AttemptId, AwayIntervalId, BlockedWorkContext,
    BlockedWorkItem, CommandId, ContentBlock, ContentHash, DecisionAnswer, DecisionHopState,
    DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionResponsePayload, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, Message, MessageId, PresenceMode, ProjectId,
    ProjectRelativePath, Role, RunId, RunState, Scope, SeatId, SetPresenceInput, TaskId, Timestamp,
    WakeId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DecisionReadContext, ProviderRegistration, Runtime, WakeDispatchInput, WakeDispatchOutcome,
    WorkExecutionInputV1,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionForRunInput, Store,
};
use std::{fs, path::Path, sync::Arc};

const CONTINUATION_OUTPUT: &str = "continued after the automatic answer";

struct Harness {
    _root: tempfile::TempDir,
    runtime: Runtime,
    store: Store,
    provider: Arc<ScriptedProvider>,
    route: RouteId,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    decision: DecisionId,
    option: DecisionOptionId,
    wake: WakeId,
    work_input: Message,
}

fn build_runtime(
    root: &Path,
    route: &RouteId,
    provider: &Arc<ScriptedProvider>,
) -> (Runtime, Store) {
    let provider_id = ProviderId::from("automatic-answer-continuation-provider");
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let runtime = Runtime::new(
        store.clone(),
        root.join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "automatic-answer-continuation-model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Continuation test provider".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    (runtime, store)
}

async fn seed_project_work(
    runtime: &Runtime,
    artifact_root: &Path,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    prompt: &str,
) -> Message {
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Automatic continuation".into(),
            std::env::temp_dir(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Worker".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    runtime
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Continue a blocked task".into(),
            outcome: "Resume after a routine choice".into(),
            done_condition: "The continuation run is recorded".into(),
            owner: seat,
            source_revision: None,
        })
        .await
        .unwrap();
    let work_input = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: prompt.into(),
        }],
    );
    let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 1,
        messages: vec![
            work_input.clone(),
            Message::new(MessageId::new(), Role::User, work_input.content().to_vec()),
        ],
    })
    .unwrap();
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work/input.json")).unwrap(),
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("application/json".into()),
    };
    write_artifact(artifact_root, &artifact, &bytes);
    runtime
        .set_work_execution_input(CommandId::new(), project, task, Actor::User, 0, artifact)
        .await
        .unwrap();
    work_input
}

fn create_routed_block(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) -> (DecisionId, DecisionOptionId) {
    let run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "automatic-answer-continuation-route".into(),
            model: "automatic-answer-continuation-model".into(),
        })
        .unwrap();
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "Which routine option should I use?".into(),
                }],
            ),
        )
        .unwrap();
    let decision = DecisionId::new();
    let option = DecisionOptionId::new();
    let created_at = Timestamp::now();
    let fixture = DecisionFixture {
        project,
        seat,
        task,
        decision,
        option,
        created_at,
    };
    let request = decision_request(&fixture);
    store
        .create_decision_for_run(CreateDecisionForRunInput {
            command_id: CommandId::new(),
            run,
            attempt: AttemptId::FIRST,
            actor: Actor::Seat(seat),
            owner: seat,
            request,
        })
        .unwrap();
    store
        .finish_run(CommandId::new(), run, RunState::Completed, seat, None)
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(seat),
            owner: Some(seat),
            user_override_reason: None,
        })
        .unwrap();
    (decision, option)
}

struct DecisionFixture {
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    decision: DecisionId,
    option: DecisionOptionId,
    created_at: Timestamp,
}

fn decision_request(fixture: &DecisionFixture) -> DecisionRequest {
    let project = fixture.project;
    let seat = fixture.seat;
    let task = fixture.task;
    let decision = fixture.decision;
    let option = fixture.option;
    let created_at = fixture.created_at;
    let scope = Scope::new(project, None, None).unwrap();
    DecisionRequest {
        id: decision,
        revision: DecisionRevision::FIRST,
        scope,
        created_at,
        origin: DecisionOrigin {
            task: Some(task),
            requester: seat,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(seat),
                entered_at: created_at,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: created_at,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            items: vec![BlockedWorkItem {
                task: Some(task),
                scope,
                summary: "One routine work item is blocked".into(),
            }],
            summary: "One blocked work item".into(),
        },
        question_kind: DecisionQuestionKind::ResolveBlock,
        question: "Which routine option should the seat use?".into(),
        response_options: vec![DecisionOption {
            id: option,
            response: DecisionResponseKind::ResolveBlock,
            label: "Continue with the reversible option".into(),
            constraints: Vec::new(),
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

async fn enable_away(runtime: &Runtime) {
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::System,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
}

async fn harness() -> Harness {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let route = RouteId::from("automatic-answer-continuation-route");
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(CONTINUATION_OUTPUT)]));
    let (runtime, store) = build_runtime(root.path(), &route, &provider);
    let work_input = seed_project_work(
        &runtime,
        &root.path().join("artifacts"),
        project,
        seat,
        task,
        "Continue the routine task after its decision is answered",
    )
    .await;
    let (decision, option) = create_routed_block(&store, project, seat, task);
    enable_away(&runtime).await;
    Harness {
        _root: root,
        runtime,
        store,
        provider,
        route,
        project,
        seat,
        task,
        decision,
        option,
        wake: WakeId::new(),
        work_input,
    }
}

fn automatic_answer(h: &Harness) -> AnswerDecisionInput {
    AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: h.decision,
            expected_revision: DecisionRevision::new(2).unwrap(),
            command: CommandId::new(),
            actor: Actor::System,
            origin: AnswerOrigin::Automatic {
                delegating_authority: Actor::User,
            },
            selected_option: h.option,
            payload: DecisionResponsePayload::ResolveBlock {
                answer: "Use the reversible option and continue".into(),
            },
            proposal: None,
            note: Some("Routine work, reversible action, no external side effect".into()),
        },
        owner: None,
        continuation_wake: Some(h.wake),
    }
}

fn assert_continuation_messages(h: &Harness) {
    let received = h
        .provider
        .requests(|requests| requests.last().map(|request| request.messages.clone()))
        .unwrap();
    assert_eq!(
        received
            .iter()
            .filter(|message| *message == &h.work_input)
            .count(),
        1
    );
    let repeated_inputs = received
        .iter()
        .filter(|message| {
            message.role() == Role::User && message.content() == h.work_input.content()
        })
        .collect::<Vec<_>>();
    assert_eq!(repeated_inputs.len(), 2);
    assert_ne!(repeated_inputs[0].id(), repeated_inputs[1].id());
    let original_index = received
        .iter()
        .position(|message| message == &h.work_input)
        .expect("the continuation preserves the original routine input");
    let question_index = received
        .iter()
        .position(|message| message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text == "Which routine option should I use?")
        }))
        .expect("the previous question stays in context");
    assert!(original_index < question_index);
    let answer_index = received
        .iter()
        .position(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text }
                    if text.contains("The user answered your earlier question for this task"))
            })
        })
        .expect("the continuation includes the structured decision answer");
    assert!(
        original_index < answer_index,
        "original routine input must precede the supplemental answer context"
    );
    assert_eq!(
        answer_index,
        received.len() - 1,
        "structured answer context is appended after existing provider context"
    );
    let answer_context = &received[answer_index];
    assert_eq!(answer_context.role(), Role::User);
    assert!(answer_context.content().iter().any(|block| {
        matches!(block, ContentBlock::Text { text }
            if text.contains("Which routine option should the seat use?")
                && text.contains("Use the reversible option and continue")
                && text.contains("Continue with the reversible option"))
    }));
}

async fn assert_dispatched_continuation(h: &Harness) {
    let pending = h
        .runtime
        .pending_wakes_due(h.project, Timestamp::now(), 8)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, h.wake);
    assert_eq!(pending[0].task, h.task);
    assert_eq!(pending[0].target, h.seat);
    assert_eq!(
        h.store
            .work_snapshot(h.project, h.task, 8)
            .unwrap()
            .blocked_reason,
        None
    );
    let outcome = h
        .runtime
        .dispatch_wake(WakeDispatchInput {
            project: h.project,
            wake: pending[0].clone(),
            generate_command_id: CommandId::new(),
            route: Some(h.route.clone()),
            effort: Some(hull_providers::ProviderEffort::Low),
            max_output_tokens: Some(32),
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        WakeDispatchOutcome::Dispatched { wake, .. } if wake == h.wake
    ));
    assert_eq!(h.provider.request_count(), 1);
    assert_continuation_messages(h);
    let events = h
        .runtime
        .events_after(h.project, hull_core::EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::TranscriptCommitted { message, .. }
            if message.role() == Role::Assistant
                && message.content().iter().any(|content| {
                    matches!(content, ContentBlock::Text { text } if text == CONTINUATION_OUTPUT)
                })
    )));
    assert_eq!(
        h.runtime
            .pending_wakes_due(h.project, Timestamp::now(), 8)
            .await
            .unwrap()
            .len(),
        0
    );
}

#[tokio::test]
async fn automatic_resolve_block_answer_commits_and_dispatches_one_continuation() {
    let h = Box::pin(harness()).await;
    let answer = automatic_answer(&h);
    h.runtime
        .answer_decision_with_learning(answer.clone())
        .await
        .unwrap();
    h.runtime
        .answer_decision_with_learning(answer.clone())
        .await
        .unwrap();
    let mut altered = answer.clone();
    altered.answer.note = Some("changed after commit".into());
    assert!(matches!(
        h.runtime.answer_decision_with_learning(altered).await,
        Err(hull_runtime::RuntimeError::Store(
            hull_runtime::StoreError::CommandPayloadConflict
        ))
    ));
    let mut altered_owner = answer.clone();
    altered_owner.owner = Some(h.seat);
    assert!(matches!(
        h.runtime.answer_decision_with_learning(altered_owner).await,
        Err(hull_runtime::RuntimeError::Store(
            hull_runtime::StoreError::CommandPayloadConflict
        ))
    ));
    let mut altered_wake = answer;
    altered_wake.continuation_wake = Some(WakeId::new());
    assert!(matches!(
        h.runtime.answer_decision_with_learning(altered_wake).await,
        Err(hull_runtime::RuntimeError::Store(
            hull_runtime::StoreError::CommandPayloadConflict
        ))
    ));

    let history = h
        .runtime
        .decision_history_page(
            &DecisionReadContext::for_local_user(vec![h.project]).unwrap(),
            h.project,
            h.decision,
            None,
            8,
        )
        .await
        .unwrap();
    assert!(history.events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::DecisionAnswered { answer, .. }
            if matches!(
                answer.origin,
                AnswerOrigin::Automatic {
                    delegating_authority: Actor::User
                }
            ) && answer.actor == Actor::System
    )));
    assert_dispatched_continuation(&h).await;
    h.runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

fn write_artifact(root: &Path, artifact: &ArtifactRef, bytes: &[u8]) {
    let path = root.join(artifact.path.as_str());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
