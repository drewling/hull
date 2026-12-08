use hull_core::CreateWorkInput;
use hull_core::{
    Actor, AnswerOrigin, ArtifactRef, AttemptId, AwayIntervalId, BlockedWorkContext,
    BlockedWorkItem, CommandId, ContentBlock, ContentHash, DecisionAnswer, DecisionId,
    DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest,
    DecisionResponseKind, DecisionResponsePayload, DecisionRevision, DecisionState,
    DecisionUrgency, Message, MessageId, PresenceMode, ProjectId, ProjectRelativePath, Role, RunId,
    RunState, Scope, SeatId, SetPresenceInput, TaskId, Timestamp, WakeId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DecisionReadContext, HostProviderRouteSettings, ProviderRegistration, Runtime, ShutdownMode,
    WakeDispatchInput, WakeDispatchOutcome, WorkExecutionInputV1,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::{AnswerDecisionInput, CreateDecisionForRunInput, Store};
use std::{fs, path::Path, sync::Arc, time::Duration};
use tokio::sync::Notify;

const CONTINUATION_OUTPUT: &str = "continued after the automatic answer";

struct Harness {
    _root: tempfile::TempDir,
    runtime: Runtime,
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

async fn build_runtime(root: &Path, route: &RouteId, provider: &Arc<ScriptedProvider>) -> Runtime {
    let provider_id = ProviderId::from("automatic-answer-continuation-provider");
    Runtime::open_with_providers(
        root,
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
    .await
    .unwrap()
}

fn set_default_provider_route(runtime: &Runtime, route: &RouteId) {
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route.clone()),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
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
            project,
            "Automatic continuation".into(),
            artifact_root.parent().unwrap().to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Continue a blocked task".into(),
            outcome: "Resume after a routine choice".into(),
            done_condition: "The continuation run is recorded".into(),
            owner: seat,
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
        .set_work_execution_input(project, task, 0, artifact)
        .await
        .unwrap();
    work_input
}

#[tokio::test]
async fn execution_input_replacement_requires_matching_project() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(Vec::new()));
    let runtime = build_runtime(root.path(), &RouteId::from("input-test"), &provider).await;
    let project = ProjectId::new();
    let other = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let original_message = seed_project_work(
        &runtime,
        &root.path().join("artifacts"),
        project,
        seat,
        task,
        "Original input",
    )
    .await;
    let original = runtime
        .work_snapshot(project, task, 1)
        .await
        .unwrap()
        .execution_input
        .unwrap();
    let replacement = runtime
        .write_work_execution_input_artifact(project, task, vec![original_message.clone()])
        .await
        .unwrap();
    let other_root = root.path().join("other");
    fs::create_dir(&other_root).unwrap();
    runtime
        .create_project(other, "Other".into(), other_root)
        .await
        .unwrap();
    let foreign_input = runtime
        .write_task_execution_input_artifact(other, task, vec![original_message])
        .await
        .unwrap();
    assert!(matches!(
        runtime
            .set_work_execution_input(other, task, 1, foreign_input)
            .await,
        Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::ProjectNotFound
    ));
    assert_eq!(
        runtime
            .work_snapshot(project, task, 1)
            .await
            .unwrap()
            .execution_input,
        Some(original)
    );
    runtime
        .set_work_execution_input(project, task, 1, replacement.clone())
        .await
        .unwrap();
    assert_eq!(
        runtime
            .work_snapshot(project, task, 1)
            .await
            .unwrap()
            .execution_input
            .unwrap()
            .artifact,
        replacement
    );
}

fn create_block(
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
    let decision = DecisionId::new();
    let call = hull_core::ToolCallId::from_uuid(decision.as_uuid());
    let assistant_message = MessageId::new();
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            &Message::new(
                assistant_message,
                Role::Assistant,
                vec![
                    ContentBlock::Text {
                        text: "Which routine option should I use?".into(),
                    },
                    ContentBlock::ToolCall(
                        hull_core::ToolCall::new(call, "project.ask_user", serde_json::json!({}))
                            .unwrap(),
                    ),
                ],
            ),
        )
        .unwrap();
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
            source: hull_core::DecisionSource::ToolCall {
                run,
                attempt: AttemptId::FIRST,
                assistant_message,
                call,
            },
            actor: Actor::Seat(seat),
            owner: seat,
            request,
        })
        .unwrap();
    store
        .finish_run(run, RunState::Completed, seat, None)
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
        scope: hull_core::DecisionScope::Project(scope),
        created_at,
        origin: DecisionOrigin {
            task: Some(task),
            requester: seat,
        },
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
            actor: Actor::System,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
}

async fn harness() -> Harness {
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(CONTINUATION_OUTPUT)]));
    harness_with_provider(provider).await
}

async fn harness_with_provider(provider: Arc<ScriptedProvider>) -> Harness {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let route = RouteId::from("automatic-answer-continuation-route");
    let runtime = build_runtime(root.path(), &route, &provider).await;
    let work_input = seed_project_work(
        &runtime,
        &root.path().join("artifacts"),
        project,
        seat,
        task,
        "Continue the routine task after its decision is answered",
    )
    .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let (decision, option) = create_block(&store, project, seat, task);
    drop(store);
    let runtime = build_runtime(root.path(), &route, &provider).await;
    runtime.pin_project_roots().await.unwrap();
    enable_away(&runtime).await;
    Harness {
        _root: root,
        runtime,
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
    assert_eq!(
        pending[0].target,
        hull_core::WakeTarget::Project {
            project: h.project,
            task: h.task,
            seat: h.seat,
        }
    );
    assert_eq!(
        h.runtime
            .work_snapshot(h.project, h.task, 8)
            .await
            .unwrap()
            .blocked_reason,
        None
    );
    let outcome = h
        .runtime
        .dispatch_wake(WakeDispatchInput {
            project: Some(h.project),
            wake: pending[0].clone(),
            route: Some(h.route.clone()),
            effort: Some("low".into()),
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
    let continuation_run = h
        .runtime
        .latest_run_for_seat(Some(h.project), h.seat)
        .await
        .unwrap()
        .expect("the continuation run remains the seat's latest run");
    let transcript = h
        .runtime
        .transcript_page(Some(h.project), continuation_run, None, 100, 65_536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|block| {
        block.message.role() == Role::Assistant
            && block.message.content().iter().any(|content| {
                matches!(content, ContentBlock::Text { text } if text == CONTINUATION_OUTPUT)
            })
    }));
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
async fn wake_dispatch_returns_after_durable_admission_while_provider_is_held() {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn(CONTINUATION_OUTPUT)])
            .with_gate(started.clone(), release.clone()),
    );
    let h = Box::pin(harness_with_provider(provider.clone())).await;
    set_default_provider_route(&h.runtime, &h.route);
    h.runtime
        .answer_decision(automatic_answer(&h))
        .await
        .unwrap();
    let mut pending = h
        .runtime
        .pending_wakes_due(h.project, Timestamp::now(), 8)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    let wake = pending.remove(0);
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        h.runtime.dispatch_wake_until_admitted(WakeDispatchInput {
            project: Some(h.project),
            wake: wake.clone(),
            route: Some(h.route.clone()),
            effort: None,
            max_output_tokens: None,
        }),
    )
    .await
    .expect("wake dispatch must return without waiting for the provider")
    .unwrap();
    let hull_runtime::WakeDispatchStart::Dispatched { mut delivery, .. } = result else {
        panic!("the eligible wake must be admitted");
    };
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the admitted run reaches the provider");
    assert_eq!(provider.request_count(), 1);
    assert!(matches!(
        delivery.completion.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));
    assert!(matches!(
        h.runtime
            .dispatch_wake(WakeDispatchInput {
                project: Some(h.project),
                wake,
                route: Some(h.route.clone()),
                effort: None,
                max_output_tokens: None,
            })
            .await,
        Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::OwnerBusy
    ));
    release.notify_one();
    assert!(delivery.completion.await.unwrap().is_ok());
    h.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn automatic_resolve_block_answer_commits_and_dispatches_one_continuation() {
    let h = Box::pin(harness()).await;
    let answer = automatic_answer(&h);
    h.runtime.answer_decision(answer.clone()).await.unwrap();
    h.runtime.answer_decision(answer.clone()).await.unwrap();
    let mut altered = answer.clone();
    altered.answer.note = Some("changed after commit".into());
    assert!(matches!(
        h.runtime.answer_decision(altered).await,
        Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::CommandPayloadConflict
    ));
    let mut altered_owner = answer.clone();
    altered_owner.owner = Some(h.seat);
    assert!(matches!(
        h.runtime.answer_decision(altered_owner).await,
        Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::CommandPayloadConflict
    ));
    let mut altered_wake = answer;
    altered_wake.continuation_wake = Some(WakeId::new());
    assert!(matches!(
        h.runtime.answer_decision(altered_wake).await,
        Err(hull_runtime::RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::CommandPayloadConflict
    ));

    let history = h
        .runtime
        .decision_history_page(
            &DecisionReadContext::for_local_user(vec![h.project]).unwrap(),
            h.project,
            h.decision,
            None,
        )
        .await
        .unwrap();
    assert!(
        history
            .items
            .iter()
            .any(|item| item.kind == hull_core::DecisionActivityKind::Answered)
    );
    let record = h
        .runtime
        .get_decision(
            &DecisionReadContext::for_local_user(vec![h.project]).unwrap(),
            h.project,
            h.decision,
        )
        .await
        .unwrap()
        .unwrap();
    let answer = record
        .answer
        .expect("accepted answer remains authoritative");
    assert!(matches!(
        answer.origin,
        AnswerOrigin::Automatic {
            delegating_authority: Actor::User
        }
    ));
    assert_eq!(answer.actor, Actor::System);
    assert_dispatched_continuation(&h).await;
    h.runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

#[tokio::test]
async fn version_two_work_input_is_invalid_and_left_on_disk() {
    let h = Box::pin(harness()).await;
    let pinned = h
        .runtime
        .work_snapshot(h.project, h.task, 1)
        .await
        .unwrap()
        .execution_input;
    let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 2,
        messages: vec![h.work_input.clone()],
    })
    .unwrap();
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new(format!("{}/work/input-v2.json", h.project)).unwrap(),
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("application/json".into()),
    };
    let artifacts = h._root.path().join("artifacts");
    write_artifact(&artifacts, &artifact, &bytes);
    assert!(matches!(
        h.runtime
            .set_work_execution_input(h.project, h.task, 1, artifact.clone())
            .await,
        Err(hull_runtime::RuntimeError::InvalidWorkExecutionInput)
    ));
    assert_eq!(
        h.runtime
            .work_snapshot(h.project, h.task, 1)
            .await
            .unwrap()
            .execution_input,
        pinned
    );
    assert!(artifacts.join(artifact.path.as_str()).exists());
    h.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn write_artifact(root: &Path, artifact: &ArtifactRef, bytes: &[u8]) {
    let path = root.join(artifact.path.as_str());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
