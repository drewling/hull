use futures_util::stream;
use hull_core::{
    Actor, AnswerOrigin, AttemptId, BlockedWorkContext, CommandId, ContentHash, DecisionAnswer,
    DecisionHopState, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionResponsePayload,
    DecisionRevision, DecisionRouteHop, DecisionState, DecisionUrgency, DecisionValue,
    LearningControls, ModelScope, ModelSourceId, ModelStateRevision, ProjectId,
    ProjectRelativePath, QueueItemId, RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp,
    UserModelId, UserModelRevisionId,
};
use hull_providers::{
    Capability, CapabilityAvailability, Provider, ProviderEffort, ProviderError, ProviderEvent,
    ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
};
use hull_runtime::{
    ManualAnswerLearningStatus, ProviderRegistration, RewriteUserModelInput, Runtime,
    RuntimeCommand, ShutdownMode,
};
use hull_store::{AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, Store};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio_util::sync::CancellationToken;

const REWRITE_ROUTE: &str = "rewrite-route";
const REWRITE_OUTPUT: &str = r#"{"beliefs":[{"dimension":"Priorities","condition":"when choosing between clear options","belief":"prefers the reversible option","supporting":[0],"counterexamples":[],"uncertainty":"Supported"}],"insufficient_dimensions":["Tradeoffs","Risk","Taste","Communication"]}"#;

struct RewriteProvider {
    saw_text_only_low_effort: Arc<AtomicBool>,
    streams: Arc<AtomicUsize>,
}

impl Provider for RewriteProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn count_input_tokens(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        Box::pin(async { Ok(100) })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.streams.fetch_add(1, Ordering::SeqCst);
        self.saw_text_only_low_effort.store(
            request.tools().is_empty()
                && request.effort() == Some(ProviderEffort::Low)
                && request.max_output_tokens() == Some(2_048),
            Ordering::SeqCst,
        );
        Box::pin(async {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta(REWRITE_OUTPUT.to_owned())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

fn rewrite_runtime(
    root: &std::path::Path,
    saw_text_only_low_effort: Arc<AtomicBool>,
    streams: Arc<AtomicUsize>,
) -> Runtime {
    Runtime::new(
        Store::open(root.join("user-model.sqlite3")).unwrap(),
        root.join("artifacts"),
        vec![Route::new(
            RouteId::from(REWRITE_ROUTE),
            ProviderId::from("rewrite-provider"),
            "https://example.invalid",
            "gpt-6-luna",
            None,
            RouteCapabilities {
                required: [Capability::Streaming].into_iter().collect(),
                available: [Capability::Streaming].into_iter().collect(),
            },
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("rewrite-provider"),
            name: "rewrite-provider".into(),
            adapter: Arc::new(RewriteProvider {
                saw_text_only_low_effort,
                streams,
            }),
        }],
    )
    .unwrap()
}

async fn create_rewrite_task(
    runtime: &Runtime,
    root: &std::path::Path,
) -> (ProjectId, SeatId, TaskId) {
    let project = ProjectId::new();
    let owner = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "User model rewrite acceptance".into(),
            root: Some(root.to_path_buf()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "Owner".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Rebuild the user model".into(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await
        .unwrap();
    (project, owner, task)
}

fn rewrite_decision(
    project: ProjectId,
    owner: SeatId,
    selected_option: DecisionOptionId,
) -> DecisionRequest {
    let created_at = Timestamp::now();
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at,
        origin: DecisionOrigin {
            task: None,
            obligation: None,
            requester: owner,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(owner),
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
            count: 0,
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Which option should be retained?".into(),
        response_options: vec![
            DecisionOption {
                id: selected_option,
                response: DecisionResponseKind::Choose,
                label: "reversible option".into(),
                constraints: Vec::new(),
                action: None,
            },
            DecisionOption {
                id: DecisionOptionId::new(),
                response: DecisionResponseKind::Choose,
                label: "irreversible option".into(),
                constraints: Vec::new(),
                action: None,
            },
        ],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

async fn prepare_rewrite_model(
    runtime: &Runtime,
    project: ProjectId,
    owner: SeatId,
) -> (UserModelId, ModelScope, ModelSourceId, ModelStateRevision) {
    let scope = ModelScope::Project(project);
    let initial = runtime
        .get_or_create_default_user_model(scope.clone())
        .await
        .unwrap();
    let model = initial.model;
    runtime
        .set_user_model_controls(
            CommandId::new(),
            model,
            scope.clone(),
            initial.state_revision,
            LearningControls::new(true, true),
        )
        .await
        .unwrap();
    let answer_command = CommandId::new();
    let selected_option = DecisionOptionId::new();
    let request = rewrite_decision(project, owner, selected_option);
    runtime
        .submit(RuntimeCommand::CreateDecision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(owner),
            owner,
            request: request.clone(),
        }))
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::AdvanceDecisionRoute(
            AdvanceDecisionRouteInput {
                command_id: CommandId::new(),
                decision: request.id,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::Seat(owner),
                owner: Some(owner),
                user_override_reason: None,
            },
        ))
        .await
        .unwrap();
    let answer = runtime
        .answer_decision_with_learning(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: request.id,
                expected_revision: DecisionRevision::new(2).unwrap(),
                command: answer_command,
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("reversible option".into()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: None,
        })
        .await
        .unwrap();
    assert_eq!(answer.learning, ManualAnswerLearningStatus::Drained);
    let sources = runtime
        .user_model_sources_page(model, scope.clone(), None, 10)
        .await
        .unwrap()
        .sources;
    assert_eq!(sources.len(), 1);
    let source = sources[0].id();
    let ready = runtime
        .user_model_snapshot(model, scope.clone())
        .await
        .unwrap();
    (model, scope, source, ready.state_revision)
}

#[tokio::test]
async fn user_model_rewrite_uses_configured_route_without_disclosure_approval() {
    let directory = tempfile::tempdir().unwrap();
    let saw_text_only_low_effort = Arc::new(AtomicBool::new(false));
    let streams = Arc::new(AtomicUsize::new(0));
    let runtime = rewrite_runtime(
        directory.path(),
        saw_text_only_low_effort.clone(),
        streams.clone(),
    );
    let (project, owner, task) = create_rewrite_task(&runtime, directory.path()).await;
    let (model, scope, source, ready_state) = prepare_rewrite_model(&runtime, project, owner).await;
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/user-model.toml").unwrap(),
        ContentHash::sha256(b"approved user-model rewrite route"),
    );
    let outcome = runtime
        .rewrite_user_model(RewriteUserModelInput {
            command_id: CommandId::new(),
            commit_command_id: CommandId::new(),
            revision_id: UserModelRevisionId::new(),
            committed_at: Timestamp::now(),
            model,
            scope: scope.clone(),
            expected_state: ready_state,
            sources: vec![source],
            task,
            run: RunId::new(),
            attempt: AttemptId::new(),
            owner,
            route: RouteId::from(REWRITE_ROUTE),
            route_source,
        })
        .await
        .unwrap();

    let active = runtime.user_model_snapshot(model, scope).await.unwrap();
    assert_eq!(active.active_revision.unwrap().id(), outcome.revision.id());
    assert_eq!(outcome.revision.beliefs().len(), 1);
    assert_eq!(streams.load(Ordering::SeqCst), 1);
    assert!(saw_text_only_low_effort.load(Ordering::SeqCst));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
