use hull_core::CreateWorkInput;
use hull_core::{
    Actor, AnswerOrigin, AttemptId, BlockedWorkContext, BlockedWorkItem, CommandId, ContentBlock,
    DecisionAnswer, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionResponsePayload,
    DecisionRevision, DecisionState, DecisionUrgency, Message, MessageId, ProjectId, Role, RunId,
    RunState, Scope, SeatId, TaskId, Timestamp,
};
use hull_providers::RouteId;
use hull_runtime::{
    DecisionReadContext, HostProviderRouteSettings, Runtime, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::{AnswerDecisionInput, CreateDecisionForRunInput, Store};
use std::{path::Path, sync::Arc};

const CONTINUATION_OUTPUT: &str = "continued after the automatic answer";

struct Harness {
    _root: tempfile::TempDir,
    runtime: Runtime,
    provider: Arc<ScriptedProvider>,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    decision: DecisionId,
    option: DecisionOptionId,
    decision_source_run: RunId,
    work_input: Message,
}

async fn build_runtime(root: &Path, route: &RouteId, provider: &Arc<ScriptedProvider>) -> Runtime {
    let (routes, providers) = crate::scripted_registry(
        route.clone(),
        "automatic-answer-continuation-provider",
        "automatic-answer-continuation-model",
        provider.clone(),
    );
    Runtime::open_with_providers(root, routes, providers)
        .await
        .unwrap()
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
    let work_input = Message::from_text(Role::User, prompt);
    runtime
        .create_work(CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "Continue a blocked task".into(),
            outcome: "Resume after a routine choice".into(),
            done_condition: Some("The continuation run is recorded".into()),
            owner: seat,
            input: vec![
                work_input.clone(),
                Message::new(MessageId::new(), Role::User, work_input.content().to_vec()),
            ],
        })
        .await
        .unwrap();
    work_input
}

fn decision_request(
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    decision: DecisionId,
    option: DecisionOptionId,
) -> DecisionRequest {
    let scope = Scope::of_project(project);
    DecisionRequest {
        id: decision,
        revision: DecisionRevision::FIRST,
        scope: hull_core::DecisionScope::Project(scope),
        created_at: Timestamp::now(),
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

fn create_block(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) -> (DecisionId, DecisionOptionId, RunId) {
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
    let request = decision_request(project, seat, task, decision, option);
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
            about_seat: None,
        })
        .unwrap();
    store
        .finish_run(run, RunState::Completed, seat, None)
        .unwrap();
    (decision, option, run)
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
    let (decision, option, decision_source_run) = create_block(&store, project, seat, task);
    drop(store);
    let runtime = build_runtime(root.path(), &route, &provider).await;
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings::default())
        .unwrap();
    runtime.pin_project_roots().await.unwrap();
    crate::set_away(&runtime, Actor::System).await;
    Harness {
        _root: root,
        runtime,
        provider,
        project,
        seat,
        task,
        decision,
        option,
        decision_source_run,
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
                    if text.contains("Hull in Away mode answered your earlier question for this task"))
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
    assert_eq!(
        h.runtime
            .work_snapshot(h.project, h.task, 8)
            .await
            .unwrap()
            .blocked_reason,
        None
    );
    crate::deliver_saved(h._root.path(), &h.runtime).await;
    assert_eq!(h.provider.request_count(), 1);
    assert_continuation_messages(h);
    let continuation_run = h
        .runtime
        .latest_run_for_seat(Some(h.project), h.seat)
        .await
        .unwrap()
        .expect("the continuation run remains the seat's latest run");
    let recent = h
        .runtime
        .recent_seat_activity(Some(h.project), h.seat, None)
        .await
        .unwrap();
    assert_eq!(
        recent
            .runs
            .iter()
            .find(|entry| entry.run_id == continuation_run)
            .and_then(|entry| {
                assert!(entry.retry_of.is_none());
                assert!(
                    entry
                        .decision
                        .as_deref()
                        .is_some_and(|text| text.starts_with("Away answer · "))
                );
                entry.resumed_from
            }),
        Some(h.decision_source_run),
        "the continuation names the run that asked the answered decision"
    );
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
}

#[tokio::test]
async fn automatic_resolve_block_answer_commits_and_dispatches_one_continuation() {
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(CONTINUATION_OUTPUT)]));
    let h = Box::pin(harness_with_provider(provider)).await;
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
async fn connected_answer_resumes_the_pinned_task_once() {
    use hull_runtime::{AnswerRejection, QuestionAccess};
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(
        "Continued after approval",
    )]));
    let h = Box::pin(harness_with_provider(provider)).await;
    let runtime = &h.runtime;
    let client = runtime.share_question(h.project, h.decision, QuestionAccess::Control);
    let question = client.read().await.unwrap();
    assert_eq!(question.origin.task, Some(h.task));
    assert_eq!(question.blocker.unwrap().owner, h.seat);
    let response = DecisionResponsePayload::ResolveBlock {
        answer: "Use the reversible option".into(),
    };
    let mut changed = question.clone();
    changed.blocker = None;
    assert_eq!(
        client
            .answer(&changed, h.option, response.clone())
            .await
            .unwrap_err()
            .answer_rejection(),
        Some(AnswerRejection::BlockerChanged)
    );
    assert!(
        runtime
            .work_snapshot(h.project, h.task, 8)
            .await
            .unwrap()
            .blocked_reason
            .is_some()
    );
    let (first, retry) = tokio::join!(
        client.answer(&question, h.option, response.clone()),
        client.answer(&question, h.option, response.clone())
    );
    let receipt = first.unwrap();
    assert_eq!(receipt, retry.unwrap());
    assert_eq!(receipt.command, question.command);
    assert_eq!(receipt.actor, Actor::User);
    assert_eq!(receipt.origin, AnswerOrigin::Manual);
    assert_eq!(client.read().await.unwrap().answer, Some(receipt));
    assert!(runtime.answer_decision(automatic_answer(&h)).await.is_err());
    client.revoke().await;
    assert!(client.read().await.is_err());
    assert!(client.answer(&question, h.option, response).await.is_err());
    assert!(
        runtime
            .work_snapshot(h.project, h.task, 8)
            .await
            .unwrap()
            .blocked_reason
            .is_none()
    );
    crate::deliver_saved(h._root.path(), runtime).await;
    let run = runtime
        .latest_run_for_seat(Some(h.project), h.seat)
        .await
        .unwrap()
        .unwrap();
    let transcript = runtime
        .transcript_page(Some(h.project), run, None, 100, 65536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|block| {
        block
            .message
            .content()
            .iter()
            .any(|c| matches!(c,ContentBlock::Text{text} if text=="Continued after approval"))
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(h.provider.request_count(), 1);
}

#[tokio::test]
async fn connected_answer_cannot_clear_a_replacement_blocker() {
    let h = Box::pin(harness_with_provider(Arc::new(ScriptedProvider::new(
        vec![],
    ))))
    .await;
    let client =
        h.runtime
            .share_question(h.project, h.decision, hull_runtime::QuestionAccess::Control);
    let question = client.read().await.unwrap();
    h.runtime
        .block_work(h.project, h.task, h.seat, "A later blocker".into())
        .await
        .unwrap();
    let error = client
        .answer(&question, h.option, automatic_answer(&h).answer.payload)
        .await
        .unwrap_err();
    assert_eq!(
        error.answer_rejection(),
        Some(hull_runtime::AnswerRejection::BlockerChanged)
    );
    assert_eq!(client.read().await.unwrap().state, DecisionState::Open);
    assert_eq!(
        h.runtime
            .work_snapshot(h.project, h.task, 8)
            .await
            .unwrap()
            .blocked_reason
            .as_deref(),
        Some("A later blocker")
    );
    h.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(h.provider.request_count(), 0);
}

mod android;
