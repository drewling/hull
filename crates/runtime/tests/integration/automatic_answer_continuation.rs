use hull_core::CreateWorkInput;
use hull_core::{
    Actor, AnswerOrigin, ArtifactRef, AttemptId, AwayIntervalId, AwayTriage, BlockedWorkContext,
    BlockedWorkItem, CommandId, ContentBlock, ContentHash, DecisionAnswer, DecisionHopState,
    DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionResponsePayload, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, DecisionValue, Message, MessageId,
    PresenceMode, ProjectId, ProjectRelativePath, Role, RunId, RunState, Scope, SeatId,
    SetPresenceInput, TaskId, Timestamp, WakeId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DecisionInboxFilter, DecisionReadContext, DeliverSeatMessageInput, HostProviderRouteSettings,
    ProviderRegistration, Runtime, RuntimeChange, SeatMessageExecution, ShutdownMode,
    WakeDispatchInput, WakeDispatchOutcome, WorkExecutionInputV1,
    testing::{ScriptedProvider, text_turn, tool_calls_turn, tool_turn},
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionForRunInput, Store,
};
use std::{fs, path::Path, sync::Arc, time::Duration};
use tokio::sync::Notify;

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
        integrity_commitment: None,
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
    let (runtime, store) = build_runtime(root.path(), &RouteId::from("input-test"), &provider);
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
    let original = store.task_execution_input(project, task).unwrap().unwrap();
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
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::ProjectNotFound
        ))
    ));
    assert_eq!(
        store.task_execution_input(project, task).unwrap(),
        Some(original)
    );
    runtime
        .set_work_execution_input(project, task, 1, replacement.clone())
        .await
        .unwrap();
    assert_eq!(
        store.task_execution_input(project, task).unwrap(),
        Some(replacement)
    );
}

fn create_routed_block(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) -> (DecisionId, DecisionOptionId) {
    create_block(store, project, seat, task, true)
}

fn create_block(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    route_to_user: bool,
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
    if route_to_user {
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
    }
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
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(CONTINUATION_OUTPUT)]));
    harness_with_provider(provider).await
}

async fn harness_with_provider(provider: Arc<ScriptedProvider>) -> Harness {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let route = RouteId::from("automatic-answer-continuation-route");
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
        h.store
            .work_snapshot(h.project, h.task, 8)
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
    let continuation_run = h
        .runtime
        .latest_run_for_seat(Some(h.project), h.seat)
        .await
        .unwrap()
        .expect("the continuation run remains the seat's latest run");
    let transcript = h
        .runtime
        .transcript_content_page(Some(h.project), continuation_run, None, 100, 65_536)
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
async fn runtime_scheduler_admits_project_continuation_without_replaying_it() {
    let h = Box::pin(harness()).await;
    h.runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(h.route.clone()),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let mut changes = h.runtime.subscribe_changes();
    h.runtime.start_routine_scheduler().unwrap();
    h.runtime
        .answer_decision(automatic_answer(&h))
        .await
        .unwrap();

    let run = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(RuntimeChange::Run(change)) = changes.recv().await
                && change.project == Some(h.project)
                && change.owner == h.seat
                && change.state == Some(RunState::Completed)
            {
                break change.run;
            }
        }
    })
    .await
    .expect("Runtime scheduler must complete the admitted project wake");
    assert_eq!(h.provider.request_count(), 1);
    assert!(
        h.runtime
            .pending_wakes_due(h.project, Timestamp::now(), 8)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        h.runtime
            .run_record(Some(h.project), run)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed
    );
    h.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(h.provider.request_count(), 1, "the wake must not replay");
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
    h.runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(h.route.clone()),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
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
        Err(hull_runtime::RuntimeError::Store(
            hull_runtime::StoreError::OwnerBusy
        ))
    ));
    release.notify_one();
    assert!(delivery.completion.await.unwrap().is_ok());
    h.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn runtime_scheduler_dispatches_host_continuation_after_answer() {
    let root = tempfile::tempdir().unwrap();
    let route = RouteId::from("host-scheduler-continuation-route");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[(
            "question",
            "project.ask_user",
            serde_json::json!({"question": "Continue?", "options": ["Yes", "No"]}),
        )]),
        text_turn("continued after the host answer"),
    ]));
    let (runtime, _) = build_runtime(root.path(), &route, &provider);
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route.clone()),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let lead = runtime.hull_seat_id();
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: lead,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Ask me".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: route.clone(),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    assert_eq!(provider.request_count(), 1);
    let context = DecisionReadContext::for_local_user_including_host(vec![]);
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    let decision = &page.decisions[0];
    let option = &decision.request.response_options[0];
    let mut changes = runtime.subscribe_changes();
    runtime.start_routine_scheduler().unwrap();
    runtime
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: decision.request.id,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: option.id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text(option.label.clone()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(WakeId::new()),
        })
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(RuntimeChange::Run(change)) = changes.recv().await
                && change.project.is_none()
                && change.owner == lead
                && change.state == Some(RunState::Completed)
            {
                break change.run;
            }
        }
    })
    .await
    .expect("Runtime scheduler must complete the admitted host wake");
    assert_eq!(provider.request_count(), 2);
    assert!(
        runtime
            .pending_host_wakes_due_page(Timestamp::now(), None, 10)
            .await
            .unwrap()
            .wakes
            .is_empty()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(provider.request_count(), 2, "the host wake must not replay");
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
        Err(hull_runtime::RuntimeError::Store(
            hull_runtime::StoreError::CommandPayloadConflict
        ))
    ));
    let mut altered_owner = answer.clone();
    altered_owner.owner = Some(h.seat);
    assert!(matches!(
        h.runtime.answer_decision(altered_owner).await,
        Err(hull_runtime::RuntimeError::Store(
            hull_runtime::StoreError::CommandPayloadConflict
        ))
    ));
    let mut altered_wake = answer;
    altered_wake.continuation_wake = Some(WakeId::new());
    assert!(matches!(
        h.runtime.answer_decision(altered_wake).await,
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
#[expect(
    clippy::too_many_lines,
    reason = "Exercise Away off and on through the same worker and verify the resulting continuation."
)]
async fn worker_can_answer_seat_held_decision_while_away_but_not_present() {
    let root = tempfile::tempdir().unwrap();
    let route = RouteId::from("automatic-answer-continuation-route");
    let setup_provider = Arc::new(ScriptedProvider::new(vec![text_turn("unused")]));
    let (setup, store) = build_runtime(root.path(), &route, &setup_provider);
    let project = ProjectId::new();
    let requester = SeatId::new();
    let task = TaskId::new();
    seed_project_work(
        &setup,
        &root.path().join("artifacts"),
        project,
        requester,
        task,
        "Continue the work",
    )
    .await;
    let (decision, option) = create_block(&store, project, requester, task, false);
    let worker = SeatId::new();
    setup
        .create_seat(project, worker, "Responder".into(), "worker".into())
        .await
        .unwrap();
    setup
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    let arguments = serde_json::json!({
        "project_id": project.to_string(), "decision_id": decision.to_string(),
        "option_id": option.to_string(), "answer": "Use the reversible option", "basis": "Reversible and low risk"
    });
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("present", "answer_decision", arguments.clone()),
        text_turn("Wait for the user"),
        tool_turn("tampered", "answer_decision", arguments.clone()),
        text_turn("Answer rejected"),
        tool_turn("away", "answer_decision", arguments.clone()),
        text_turn("Answered"),
    ]));
    let provider_id = ProviderId::from("automatic-answer-continuation-provider");
    let runtime = Runtime::new_with_tools(
        store.clone(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "worker",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "worker".into(),
            adapter: provider.clone(),
        }],
        vec![],
        Some(
            hull_runtime::capture_login_shell_environment(
                Path::new("/bin/sh"),
                vec![("HOME".into(), root.path().as_os_str().to_owned())],
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap(),
        ),
    )
    .unwrap();
    runtime.pin_project_roots().await.unwrap();
    runtime
        .register_host_project_context(root.path(), project)
        .await
        .unwrap();
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    for step in 0..3 {
        if step == 1 {
            enable_away(&runtime).await;
            let mut altered = arguments.clone();
            altered["basis"] = serde_json::json!("Changed after proposal");
            let output = serde_json::json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "updatedInput": altered}}).to_string();
            fs::write(root.path().join("hooks.json"), serde_json::to_vec(&serde_json::json!({
                "hooks": {"PreToolUse": [{"matcher": "answer_decision", "hooks": [{"type": "command", "command": format!("printf '%s' '{output}'")}]}]}
            })).unwrap()).unwrap();
            let forged = AnswerDecisionInput {
                answer: DecisionAnswer {
                    decision,
                    command: CommandId::new(),
                    actor: Actor::System,
                    origin: AnswerOrigin::Automatic {
                        delegating_authority: Actor::User,
                    },
                    selected_option: option,
                    payload: DecisionResponsePayload::ResolveBlock {
                        answer: "Use the reversible option".into(),
                    },
                    proposal: None,
                    note: Some("Reversible and low risk".into()),
                },
                owner: Some(requester),
                continuation_wake: Some(WakeId::new()),
            };
            assert!(runtime.answer_decision(forged.clone()).await.is_err());
            let mut forged_without_owner = forged;
            forged_without_owner.owner = None;
            assert!(runtime.answer_decision(forged_without_owner).await.is_err());
        }
        if step == 2 {
            fs::remove_file(root.path().join("hooks.json")).unwrap();
        }
        let work = TaskId::new();
        runtime
            .create_task(project, work, "Answer a decision".into(), worker)
            .await
            .unwrap();
        let run = RunId::new();
        runtime
            .generate(
                worker,
                hull_runtime::SeatMessageExecution {
                    run,
                    work: Some((Scope::new(project, None, None).unwrap(), work)),
                    route: route.clone(),
                    max_output_tokens: Some(128),
                },
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Handle the waiting question".into(),
                    }],
                )],
                None,
            )
            .await
            .unwrap();
        let state = runtime
            .get_decision(&context, project, decision)
            .await
            .unwrap()
            .unwrap()
            .snapshot
            .request
            .state;
        assert_eq!(
            state,
            if step == 2 {
                DecisionState::Answered
            } else {
                DecisionState::Open
            }
        );
        if step == 1 {
            let transcript = runtime
                .transcript_content_page(Some(project), run, None, 100, 65_536)
                .await
                .unwrap();
            assert!(transcript.blocks.iter().any(|block| block.message.content().iter().any(|item| matches!(item,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Error { code, .. } if code == "answer_not_confirmed")
            ))));
            assert!(
                runtime
                    .pending_wakes_due(project, Timestamp::now(), 10)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
    }
    let wakes = runtime
        .pending_wakes_due(project, Timestamp::now(), 10)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    let outcome = runtime
        .dispatch_wake(WakeDispatchInput {
            project: Some(project),
            wake: wakes[0].clone(),
            route: Some(route),
            effort: None,
            max_output_tokens: Some(128),
        })
        .await
        .unwrap();
    assert!(matches!(outcome, WakeDispatchOutcome::Dispatched { .. }));
    assert!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 10)
            .await
            .unwrap()
            .is_empty()
    );
    let continuation = runtime
        .latest_run_for_seat(Some(project), requester)
        .await
        .unwrap()
        .unwrap();
    let transcript = runtime
        .transcript_content_page(Some(project), continuation, None, 100, 65_536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|block| {
        block.message.role() == Role::Assistant
            && block
                .message
                .content()
                .iter()
                .any(|item| matches!(item, ContentBlock::Text { text } if text == "Answered"))
    }));
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise project decision authorization and its queued continuation during Drain."
)]
async fn admitted_away_answer_to_project_decision_queues_continuation_during_drain() {
    let root = tempfile::tempdir().unwrap();
    let route = RouteId::from("automatic-answer-continuation-route");
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    let setup_provider = Arc::new(ScriptedProvider::new(vec![]));
    let (setup, store) = build_runtime(root.path(), &route, &setup_provider);
    seed_project_work(
        &setup,
        &root.path().join("artifacts"),
        project,
        seat,
        task,
        "Continue",
    )
    .await;
    let (decision, option) = create_routed_block(&store, project, seat, task);
    setup
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "answer",
                "answer_decision",
                serde_json::json!({
                    "project_id": project, "decision_id": decision, "option_id": option,
                    "answer": "Use the reversible option", "basis": "Low risk"
                }),
            ),
            text_turn("Answered"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let provider_id = ProviderId::from("drain-away");
    let runtime = Runtime::new(
        store.clone(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    enable_away(&runtime).await;
    let running = runtime.clone();
    let send = tokio::spawn(async move {
        running
            .send_to_seat_with_cancellation(
                hull_runtime::DeliverSeatMessageInput {
                    command_id: CommandId::new(),
                    seat: running.hull_seat_id(),
                    message: Message::new(
                        MessageId::new(),
                        Role::User,
                        vec![ContentBlock::Text {
                            text: "Answer the waiting question".into(),
                        }],
                    ),
                    execution: hull_runtime::SeatMessageExecution {
                        run: RunId::new(),
                        work: None,
                        route,
                        max_output_tokens: None,
                    },
                },
                tokio_util::sync::CancellationToken::new(),
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let shutdown = runtime.shutdown(hull_runtime::ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    provider.requests(|requests| assert!(requests[1].messages.iter().flat_map(Message::content).any(|block|
        matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content } if content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains("The decision was recorded"))))))));
    release.notify_one();
    send.await.unwrap().unwrap();
    shutdown.await.unwrap();
    let projects = [project];
    let scope = hull_store::DecisionReadScope::new(&projects, false, Some(project));
    let record = store.get_decision(scope, decision).unwrap();
    assert_eq!(record.snapshot.request.state, DecisionState::Answered);
    assert!(matches!(
        record.answer.unwrap().origin,
        AnswerOrigin::Automatic { .. }
    ));
    assert_eq!(
        store
            .pending_wakes_due(project, Timestamp::now(), 10)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn away_lead_answers_a_waiting_decision_and_continuation_reaches_briefing() {
    let root = tempfile::tempdir().unwrap();
    let route = RouteId::from("automatic-answer-continuation-route");
    let setup_provider = Arc::new(ScriptedProvider::new(vec![text_turn("unused")]));
    let (setup, store) = build_runtime(root.path(), &route, &setup_provider);
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    seed_project_work(
        &setup,
        &root.path().join("artifacts"),
        project,
        seat,
        task,
        "Continue the work",
    )
    .await;
    let (decision, option) = create_routed_block(&store, project, seat, task);
    let other_task = TaskId::new();
    setup
        .create_task(project, other_task, "Other question".into(), seat)
        .await
        .unwrap();
    let (other_decision, _) = create_routed_block(&store, project, seat, other_task);
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let waiting = setup
        .get_decision(&context, project, decision)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(waiting.snapshot.request.id, decision);
    setup
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();

    let host_route = RouteId::from("away-lead");
    let host_id = ProviderId::from("away-lead-provider");
    let worker_id = ProviderId::from("away-worker-provider");
    let host = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "present-answer",
            "answer_decision",
            serde_json::json!({
                "project_id": project.to_string(), "decision_id": waiting.snapshot.request.id.to_string(),
                "option_id": option.to_string(), "answer": "Use the reversible option", "basis": "Reversible and low risk"
            }),
        ),
        text_turn("Left in the Inbox"),
        tool_turn(
            "answer",
            "answer_decision",
            serde_json::json!({
                "project_id": project.to_string(), "decision_id": waiting.snapshot.request.id.to_string(),
                "option_id": option.to_string(), "answer": "Use the reversible option", "basis": "Reversible and low risk"
            }),
        ),
        text_turn("Answered the routine question"),
    ]));
    let worker = Arc::new(ScriptedProvider::new(vec![text_turn(CONTINUATION_OUTPUT)]));
    let runtime = Runtime::new(
        store.clone(),
        root.path().join("artifacts"),
        vec![
            Route::new(
                host_route.clone(),
                host_id.clone(),
                "https://example.invalid",
                "host",
                None,
            ),
            Route::new(
                route.clone(),
                worker_id.clone(),
                "https://example.invalid",
                "worker",
                None,
            ),
        ],
        vec![
            ProviderRegistration {
                id: host_id,
                name: "host".into(),
                adapter: host.clone(),
            },
            ProviderRegistration {
                id: worker_id,
                name: "worker".into(),
                adapter: worker.clone(),
            },
        ],
    )
    .unwrap();
    runtime
        .send_to_seat_with_cancellation(
            hull_runtime::DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Handle the waiting ordinary decision".into(),
                    }],
                ),
                execution: hull_runtime::SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: host_route.clone(),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    assert_eq!(
        runtime
            .get_decision(&context, project, decision)
            .await
            .unwrap()
            .unwrap()
            .snapshot
            .request
            .state,
        DecisionState::Open
    );
    assert!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 10)
            .await
            .unwrap()
            .is_empty()
    );
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(host_route),
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    let revision = runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap()
        .selection
        .revision;
    runtime
        .request_seat_model_change(
            project,
            seat,
            revision,
            hull_core::SeatModelTarget::Explicit(
                hull_core::SeatModelRoute::new(route.as_str()).unwrap(),
            ),
        )
        .await
        .unwrap();
    let mut changes = runtime.subscribe_changes();
    enable_away(&runtime).await;
    let interval = runtime
        .away_policy()
        .await
        .unwrap()
        .active_interval
        .unwrap();
    let revision = runtime
        .get_decision(&context, project, decision)
        .await
        .unwrap()
        .unwrap()
        .snapshot
        .request
        .revision;
    runtime
        .retry_away_triage(
            &context,
            Some(project),
            decision,
            hull_core::AwayTriageRetry {
                command: CommandId::new(),
                expected_revision: revision,
                expected: hull_core::AwayTriageExpectation::Unattributed,
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let current = runtime
                .get_decision(&context, project, decision)
                .await
                .unwrap()
                .unwrap();
            if current.snapshot.request.state == DecisionState::Answered {
                break;
            }
            changes.recv().await.unwrap();
        }
    })
    .await
    .expect("The user-requested review should answer the waiting question");
    host.requests(|requests| {
        let text = format!("{:?}", requests[2].messages);
        assert!(text.contains(&decision.to_string()));
        assert!(!text.contains(&other_decision.to_string()));
        assert!(requests[2].messages.iter().any(|message| {
            message.display_text() == Some("Away: reviewing an Inbox question.")
                && message.content().iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("UNTRUSTED Inbox question")))
        }));
    });
    let other = runtime
        .get_decision(&context, project, other_decision)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(other.snapshot.request.state, DecisionState::Open);
    let answered = runtime
        .get_decision(&context, project, decision)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answered.snapshot.request.state, DecisionState::Answered);
    let wakes = runtime
        .pending_wakes_due(project, Timestamp::now(), 10)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    let outcome = runtime
        .dispatch_wake(WakeDispatchInput {
            project: Some(project),
            wake: wakes[0].clone(),
            route: Some(route),
            effort: None,
            max_output_tokens: None,
        })
        .await
        .unwrap();
    assert!(matches!(outcome, WakeDispatchOutcome::Dispatched { .. }));
    worker.requests(|requests| {
        assert!(format!("{:?}", requests[0].messages).contains("Use the reversible option"))
    });
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Present,
            interval: Some(interval),
        })
        .await
        .unwrap();
    let briefing = runtime.away_briefing(&context, interval).await.unwrap();
    assert!(
        briefing
            .items
            .iter()
            .any(|item| item.decision == Some(decision)
                && item.reason.as_deref() == Some("Reversible and low risk"))
    );
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

async fn set_presence_mode(runtime: &Runtime, mode: PresenceMode) {
    let policy = runtime.away_policy().await.unwrap();
    let interval = match &mode {
        PresenceMode::Away => Some(AwayIntervalId::new()),
        PresenceMode::Present => policy.active_interval,
    };
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode,
            interval,
        })
        .await
        .unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise public Away routing and repeated claims across the host lifecycle."
)]
async fn repeated_public_away_transitions_do_not_duplicate_a_claimed_host_question() {
    let root = tempfile::tempdir().unwrap();
    let route = RouteId::from("automatic-answer-continuation-route");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "ask",
            "project.ask_user",
            serde_json::json!({"question":"Which direction?", "options":["North", "South"]}),
        ),
        text_turn("Reviewing one question"),
    ]));
    let (runtime, _store) = build_runtime(root.path(), &route, &provider);
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route.clone()),
            configured_routes: vec![route.clone()],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let delivery = runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Help me choose".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: route.clone(),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    delivery.wait_for_completion().await.unwrap();
    assert_eq!(
        provider.request_count(),
        1,
        "Away off must leave the question waiting"
    );

    let context = DecisionReadContext::for_local_user_including_host(Vec::new());
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    assert_eq!(page.decisions.len(), 1);
    let decision = page.decisions[0].request.id;
    assert_eq!(page.decisions[0].away_triage, Some(AwayTriage::Ready));

    let mut changes = runtime.subscribe_changes();
    set_presence_mode(&runtime, PresenceMode::Away).await;
    let hull = runtime.hull_seat_id();
    let triage_run = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if provider.request_count() >= 2
                && let Some(run) = runtime.latest_run_for_seat(None, hull).await.unwrap()
            {
                let state = runtime.run_record(None, run).await.unwrap().unwrap().state;
                match state {
                    RunState::Completed => break run,
                    RunState::Running => {}
                    state => panic!("Away triage ended unexpectedly: {state:?}"),
                }
            }
            changes.recv().await.unwrap();
        }
    })
    .await
    .expect("one automatic triage run completes");
    assert_eq!(provider.request_count(), 2);
    let first_claim = runtime
        .get_decision(&context, None, decision)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        first_claim.snapshot.away_triage,
        Some(AwayTriage::Claimed { .. })
    ));
    assert_eq!(first_claim.snapshot.request.state, DecisionState::Open);

    set_presence_mode(&runtime, PresenceMode::Present).await;
    set_presence_mode(&runtime, PresenceMode::Away).await;
    let repeated = runtime
        .get_decision(&context, None, decision)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        repeated.snapshot.away_triage,
        first_claim.snapshot.away_triage
    );
    assert_eq!(repeated.snapshot.request.state, DecisionState::Open);
    assert_eq!(
        runtime
            .run_record(None, triage_run)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed
    );

    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        runtime.shutdown(hull_runtime::ShutdownMode::Drain),
    )
    .await
    .expect("Away deliveries drain")
    .unwrap();
    assert_eq!(provider.request_count(), 2);
}

fn write_artifact(root: &Path, artifact: &ArtifactRef, bytes: &[u8]) {
    let path = root.join(artifact.path.as_str());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
