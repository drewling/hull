use futures_util::stream;
use hull_core::{
    Actor, AttemptId, BlockedWorkContext, CommandId, DecisionAnswer, DecisionHopState, DecisionId,
    DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest,
    DecisionResponseKind, DecisionResponsePayload, DecisionRevision, DecisionRouteHop,
    DecisionState, DecisionUrgency, DecisionValue, LearningControls, ModelScope, ModelSource,
    ModelSourceId, ModelStateRevision, ProjectId, ProjectRelativePath, QueueItemId, RunId, Scope,
    SeatId, SourcePermissions, SourceRevision, SourceStatus, TaskId, Timestamp, UserModelId,
    UserModelRevisionId,
};
use hull_providers::{
    Capability, CapabilityAvailability, DisclosureCategory, Provider, ProviderEffort,
    ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream,
    Route, RouteCapabilities, RouteId,
};
use hull_runtime::{
    ImportCandidateState, ProviderRegistration, RewriteUserModelInput, Runtime, RuntimeCommand,
    RuntimeError,
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, CreateWorkInput, Store,
    StoreError,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::{env, fs};
use tokio_util::sync::CancellationToken;

const REWRITE_ROUTE: &str = "rewrite-route";
const REWRITE_OUTPUT: &str = r#"{"beliefs":[{"dimension":"Priorities","condition":"when choosing between clear options","belief":"prefers the reversible option","supporting":[0],"counterexamples":[],"uncertainty":"Supported"}],"insufficient_dimensions":["Tradeoffs","Risk","Taste","Communication"]}"#;

struct RewriteProvider {
    saw_text_only_low_effort: Arc<AtomicBool>,
    streams: Arc<AtomicUsize>,
    count: u32,
    output: String,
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
        let count = self.count;
        Box::pin(async move { Ok(count) })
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
        let output = self.output.clone();
        Box::pin(async move {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta(output)),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

#[tokio::test]
async fn user_model_facade_reads_persisted_state_and_cas_updates_controls() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("user-model.sqlite3")).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let model = UserModelId::new();
    let scope = ModelScope::OwnerGlobal;

    let initial = runtime
        .user_model_snapshot(model, scope.clone())
        .await
        .unwrap();
    assert_eq!(initial.model, model);
    assert_eq!(initial.scope, scope);
    assert!(!initial.controls.learn_enabled());
    assert!(!initial.controls.use_enabled());
    assert!(initial.active_revision.is_none());

    let evidence = runtime
        .user_model_evidence_page(model, scope.clone(), None, 10, 16 * 1024)
        .await
        .unwrap();
    assert_eq!(evidence.episodes.len(), 0);
    assert!(evidence.next.is_none());

    let sources = runtime
        .user_model_sources_page(model, scope.clone(), None, 10)
        .await
        .unwrap();
    assert_eq!(sources.sources.len(), 0);
    assert!(sources.next.is_none());

    runtime
        .set_user_model_controls(
            CommandId::new(),
            model,
            scope.clone(),
            ModelStateRevision::new(0),
            LearningControls::new(true, false),
        )
        .await
        .unwrap();

    let updated = runtime
        .user_model_snapshot(model, scope.clone())
        .await
        .unwrap();
    assert!(updated.controls.learn_enabled());
    assert!(!updated.controls.use_enabled());
    assert!(updated.state_revision.get() > initial.state_revision.get());

    let stale = runtime
        .set_user_model_controls(
            CommandId::new(),
            model,
            scope,
            ModelStateRevision::new(0),
            LearningControls::new(false, false),
        )
        .await;
    assert!(matches!(
        stale,
        Err(RuntimeError::Store(StoreError::RevisionConflict))
    ));
}

#[tokio::test]
async fn runtime_import_preview_is_local_and_leaves_candidates_pending() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("preferences.md");
    std::fs::write(
        &source,
        "Prefer reversible changes.\n\nAsk before deleting data.",
    )
    .unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("user-model.sqlite3")).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();

    let preview = runtime
        .preview_user_model_import(vec![source])
        .await
        .unwrap();

    assert_eq!(preview.candidate_count(), 2);
    assert!(
        preview
            .sources()
            .iter()
            .flat_map(hull_runtime::ImportSourcePreview::candidates)
            .all(|candidate| candidate.state() == ImportCandidateState::Pending)
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join("preferences.md")).unwrap(),
        "Prefer reversible changes.\n\nAsk before deleting data."
    );
}

#[tokio::test]
async fn ingestion_records_only_manual_answers_and_replay_does_not_duplicate_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = ingestion_fixture(&directory).await;

    let automatic_answer = answer_payload(
        &fixture.automatic,
        Actor::System,
        hull_core::AnswerOrigin::Automatic {
            delegating_authority: Actor::User,
        },
    );
    assert!(
        fixture
            .runtime
            .submit(RuntimeCommand::AnswerDecision(automatic_answer))
            .await
            .is_err()
    );
    fixture
        .runtime
        .submit(RuntimeCommand::AnswerDecision(answer_payload(
            &fixture.manual,
            Actor::User,
            hull_core::AnswerOrigin::Manual,
        )))
        .await
        .unwrap();

    let first = fixture
        .runtime
        .ingest_user_behavior(
            CommandId::new(),
            fixture.model,
            fixture.scope.clone(),
            fixture.source.clone(),
            fixture.before_answers.event_cursor,
            fixture.before_answers.state_revision,
            100,
        )
        .await
        .unwrap();
    assert_eq!(first.recorded, 1);
    assert!(first.next_cursor > fixture.before_answers.event_cursor);

    let after_first = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap();
    let replay = fixture
        .runtime
        .ingest_user_behavior(
            CommandId::new(),
            fixture.model,
            fixture.scope.clone(),
            fixture.source,
            fixture.before_answers.event_cursor,
            after_first.state_revision,
            100,
        )
        .await
        .unwrap();
    assert!(replay.next_cursor > fixture.before_answers.event_cursor);
    let evidence = fixture
        .runtime
        .user_model_evidence_page(fixture.model, fixture.scope, None, 10, 16 * 1024)
        .await
        .unwrap();
    assert_eq!(evidence.episodes.len(), 1);
    assert_eq!(evidence.episodes[0].selection_or_correction(), "keep");
    assert_eq!(
        evidence.episodes[0].trust(),
        hull_core::EvidenceTrust::ObservedUserChoice
    );
}

#[tokio::test]
async fn bounded_rewrite_uses_approved_evidence_and_text_only_generation() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = ingestion_fixture(&directory).await;
    let (project, task, expected_state) = prepare_rewrite(&fixture).await;
    let outcome = fixture
        .runtime
        .rewrite_user_model(rewrite_input(&fixture, project, task, expected_state))
        .await
        .unwrap();

    let active = fixture
        .runtime
        .user_model_snapshot(fixture.model, ModelScope::Project(project))
        .await
        .unwrap();
    assert_eq!(active.active_revision.unwrap().id(), outcome.revision.id());
    assert_eq!(outcome.revision.beliefs().len(), 1);
    assert_eq!(fixture.streams.load(Ordering::SeqCst), 1);
    assert!(fixture.saw_text_only_low_effort.load(Ordering::SeqCst));
}

#[tokio::test]
async fn optional_live_luna_rewrite_uses_bounded_synthetic_evidence() {
    if env::var("HULL_RUN_REAL_PROVIDER_ACCEPTANCE")
        .ok()
        .as_deref()
        != Some("1")
    {
        eprintln!("skipped live user-model rewrite; enable HULL_RUN_REAL_PROVIDER_ACCEPTANCE=1");
        return;
    }
    let auth_dir = env::var_os("HULL_REAL_PROVIDER_AUTH_DATA_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .map(|home| std::path::PathBuf::from(home).join("Library/Application Support/Hull"))
        })
        .expect("HOME must identify the signed-in Hull data directory");
    let directory = tempfile::tempdir().unwrap();
    for name in ["provider-routes.json", "provider-auth.json"] {
        fs::copy(auth_dir.join(name), directory.path().join(name))
            .unwrap_or_else(|_| panic!("could not copy configured {name} metadata"));
    }
    let configured = hull_runtime::load_host_provider_routes(directory.path()).unwrap();
    let route = RouteId::from("luna");
    assert!(
        configured
            .routes
            .iter()
            .any(|configured| configured.id == route)
    );
    let route_source = configured.route_source.expect("configured route source");
    let store = Store::open(directory.path().join("user-model.sqlite3")).unwrap();
    let runtime = Runtime::new(
        store.clone(),
        directory.path().join("artifacts"),
        configured.routes,
        configured.providers,
    )
    .unwrap();
    let fixture = seeded_ingestion_fixture(
        &directory,
        store,
        runtime,
        route,
        route_source,
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    )
    .await;
    let (project, task, expected_state) = prepare_rewrite(&fixture).await;
    let outcome = fixture
        .runtime
        .rewrite_user_model(rewrite_input(&fixture, project, task, expected_state))
        .await
        .expect("real Luna low rewrite should complete");

    assert_ne!(outcome.revision.beliefs(), []);
    println!(
        "Real Luna low rewrite succeeded: revision={:?}, beliefs={}, first_belief={}",
        outcome.revision.revision(),
        outcome.revision.beliefs().len(),
        serde_json::to_string(&outcome.revision.beliefs()[0]).unwrap()
    );
}

async fn prepare_rewrite(fixture: &IngestionFixture) -> (ProjectId, TaskId, ModelStateRevision) {
    fixture
        .runtime
        .submit(RuntimeCommand::AnswerDecision(answer_payload(
            &fixture.manual,
            Actor::User,
            hull_core::AnswerOrigin::Manual,
        )))
        .await
        .unwrap();
    let ingestion = fixture
        .runtime
        .ingest_user_behavior(
            CommandId::new(),
            fixture.model,
            fixture.scope.clone(),
            fixture.source.clone(),
            fixture.before_answers.event_cursor,
            fixture.before_answers.state_revision,
            100,
        )
        .await
        .unwrap();
    fixture
        .runtime
        .set_user_model_controls(
            CommandId::new(),
            fixture.model,
            fixture.scope.clone(),
            ingestion.state_revision,
            LearningControls::new(true, true),
        )
        .await
        .unwrap();
    let snapshot = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap();
    let project = match fixture.scope {
        ModelScope::Project(project) => project,
        ModelScope::OwnerGlobal => unreachable!("fixture is project scoped"),
    };
    let task = TaskId::new();
    fixture
        .runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Rebuild the user model".into(),
            queue_item: QueueItemId::new(),
            owner: fixture.requester,
        })
        .await
        .unwrap();
    (project, task, snapshot.state_revision)
}

fn rewrite_input(
    fixture: &IngestionFixture,
    project: ProjectId,
    task: TaskId,
    expected_state: ModelStateRevision,
) -> RewriteUserModelInput {
    RewriteUserModelInput {
        command_id: CommandId::new(),
        commit_command_id: CommandId::new(),
        revision_id: UserModelRevisionId::new(),
        committed_at: Timestamp::now(),
        model: fixture.model,
        scope: ModelScope::Project(project),
        expected_state,
        sources: vec![fixture.source.id()],
        task,
        run: RunId::new(),
        attempt: AttemptId::new(),
        owner: fixture.requester,
        route: fixture.route.clone(),
        route_source: fixture.route_source.clone(),
    }
}

struct IngestionFixture {
    runtime: Runtime,
    model: UserModelId,
    requester: SeatId,
    scope: ModelScope,
    source: ModelSource,
    before_answers: hull_store::UserModelSnapshot,
    automatic: DecisionRequest,
    manual: DecisionRequest,
    route: RouteId,
    route_source: SourceRevision,
    saw_text_only_low_effort: Arc<AtomicBool>,
    streams: Arc<AtomicUsize>,
}

async fn ingestion_fixture(directory: &tempfile::TempDir) -> IngestionFixture {
    let store = Store::open(directory.path().join("user-model.sqlite3")).unwrap();
    let saw_text_only_low_effort = Arc::new(AtomicBool::new(false));
    let streams = Arc::new(AtomicUsize::new(0));
    let route = RouteId::from(REWRITE_ROUTE);
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/user-model.toml").unwrap(),
        hull_core::ContentHash::sha256(b"approved user-model rewrite route"),
    );
    let runtime = Runtime::new(
        store.clone(),
        directory.path().join("artifacts"),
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
            [DisclosureCategory::Project].into_iter().collect(),
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("rewrite-provider"),
            name: "rewrite-provider".into(),
            adapter: Arc::new(RewriteProvider {
                saw_text_only_low_effort: saw_text_only_low_effort.clone(),
                streams: streams.clone(),
                count: 100,
                output: REWRITE_OUTPUT.into(),
            }),
        }],
    )
    .unwrap();
    seeded_ingestion_fixture(
        directory,
        store,
        runtime,
        route,
        route_source,
        saw_text_only_low_effort,
        streams,
    )
    .await
}

async fn seeded_ingestion_fixture(
    directory: &tempfile::TempDir,
    store: Store,
    runtime: Runtime,
    route: RouteId,
    route_source: SourceRevision,
    saw_text_only_low_effort: Arc<AtomicBool>,
    streams: Arc<AtomicUsize>,
) -> IngestionFixture {
    let project = ProjectId::new();
    let requester = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "User model ingestion acceptance".into(),
            root: Some(directory.path().to_path_buf()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: requester,
            name: "Requester".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();

    let automatic = create_routed_decision(&runtime, &store, project, requester).await;
    let manual = create_routed_decision(&runtime, &store, project, requester).await;
    let model = UserModelId::new();
    let scope = ModelScope::Project(project);
    runtime
        .set_user_model_controls(
            CommandId::new(),
            model,
            scope.clone(),
            ModelStateRevision::new(0),
            LearningControls::new(true, false),
        )
        .await
        .unwrap();
    let before_answers = runtime
        .user_model_snapshot(model, scope.clone())
        .await
        .unwrap();
    let source = ModelSource::new(
        ModelSourceId::new(),
        scope.clone(),
        SourceRevision::new(
            ProjectRelativePath::new("decision-journal.jsonl").unwrap(),
            hull_core::ContentHash::sha256(b"local decision journal"),
        ),
        "decision-journal-v1".into(),
        SourcePermissions::new(true, true, vec![route.as_str().into()]).unwrap(),
        SourceStatus::Active,
        Timestamp::from_utc(chrono::Utc::now()),
    )
    .unwrap();
    IngestionFixture {
        runtime,
        model,
        requester,
        scope,
        source,
        before_answers,
        automatic,
        manual,
        route,
        route_source,
        saw_text_only_low_effort,
        streams,
    }
}

async fn create_routed_decision(
    runtime: &Runtime,
    store: &Store,
    project: ProjectId,
    requester: SeatId,
) -> DecisionRequest {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Answer the test decision".into(),
            outcome: "The decision is recorded".into(),
            done_condition: "The decision is answered".into(),
            first_obligation: item,
            owner: requester,
            source_revision: None,
        })
        .unwrap();
    let now = Timestamp::from_utc(chrono::Utc::now());
    let fence = store
        .acquire_owner(
            requester,
            "user-model-ingestion-test",
            Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence;
    let request = DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at: now,
        origin: DecisionOrigin {
            task: Some(task),
            obligation: Some(item),
            requester,
            requester_generation: fence.generation,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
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
        question: "Which option should be kept?".into(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::Choose,
            label: "Keep the current choice".into(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
    };
    runtime
        .submit(RuntimeCommand::CreateDecision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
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
                actor: Actor::Seat(requester),
                fence: Some(fence),
                user_override_reason: None,
            },
        ))
        .await
        .unwrap();
    store
        .release_owner(fence, "user-model-ingestion-test")
        .unwrap();
    request
}

fn answer_payload(
    request: &DecisionRequest,
    actor: Actor,
    origin: hull_core::AnswerOrigin,
) -> AnswerDecisionInput {
    AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: request.id,
            expected_revision: DecisionRevision::new(2).unwrap(),
            command: CommandId::new(),
            actor,
            origin,
            selected_option: request.response_options[0].id,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("keep".into()),
            },
            proposal: None,
            note: None,
        },
        fence: None,
        continuation_wake: None,
    }
}
