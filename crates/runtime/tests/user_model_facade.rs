use futures_util::stream;
use hull_core::{
    Actor, AttemptId, BlockedWorkContext, CommandId, DecisionAnswer, DecisionHopState, DecisionId,
    DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest,
    DecisionResponseKind, DecisionResponsePayload, DecisionRevision, DecisionRouteHop,
    DecisionState, DecisionUrgency, DecisionValue, EvidenceEpisode, EvidenceEpisodeId,
    EvidenceEpisodeInput, EvidenceTrust, LearningControls, ModelProposalConfidence,
    ModelProposalReplayKey, ModelScope, ModelSource, ModelSourceId, ModelStateRevision, ProjectId,
    ProjectRelativePath, QueueItemId, RunId, Scope, SeatId, SourcePermissions, SourceRevision,
    SourceStatus, TaskId, Timestamp, UserModelId, UserModelProposalId, UserModelRevisionId,
};
use hull_providers::{
    Capability, CapabilityAvailability, Provider, ProviderEffort, ProviderError, ProviderEvent,
    ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
};
use hull_runtime::{
    DecisionReadContext, GenerateDecisionProposalInput, ImportCandidateState,
    ManualAnswerLearningStatus, ProviderRegistration, RewriteUserModelInput, Runtime,
    RuntimeCommand, RuntimeError, ShutdownMode, TransitionDecisionProposalInput,
};
use hull_store::{
    AdoptImportedEvidenceInput, AdvanceDecisionRouteInput, AnswerDecisionInput,
    CreateDecisionInput, CreateWorkInput, ImportedEvidenceSource, SetLearningControlsInput, Store,
    StoreError,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::{fs, future::Future, pin::Pin};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const REWRITE_ROUTE: &str = "rewrite-route";
const REWRITE_OUTPUT: &str = r#"{"beliefs":[{"dimension":"Priorities","condition":"when choosing between clear options","belief":"prefers the reversible option","supporting":[0],"counterexamples":[],"uncertainty":"Supported"}],"insufficient_dimensions":["Tradeoffs","Risk","Taste","Communication"]}"#;
const PROPOSAL_OUTPUT: &str = r#"{"selected_option":0,"payload":{"kind":"choose","value":{"value":{"kind":"text","value":"keep"}}},"basis":"The cited choice supports keeping the current choice in this instance.","evidence":[0]}"#;

#[derive(Default)]
struct RetrySignalClock {
    first_retry_started: Notify,
    release_first_retry: Notify,
    second_retry_started: Notify,
    release_second_retry: Notify,
    sleep_count: AtomicUsize,
}

impl hull_runtime::SchedulerClock for RetrySignalClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    fn sleep_until<'a>(
        &'a self,
        _wall_deadline: Timestamp,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            match self.sleep_count.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    self.first_retry_started.notify_one();
                    self.release_first_retry.notified().await;
                }
                1 => {
                    self.second_retry_started.notify_one();
                    self.release_second_retry.notified().await;
                }
                _ => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
            }
        })
    }
}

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
        let is_proposal = request.max_output_tokens() == Some(1_024);
        let output = if is_proposal {
            PROPOSAL_OUTPUT.to_owned()
        } else {
            self.output.clone()
        };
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
async fn default_user_model_identity_and_controls_survive_runtime_restart() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("user-model.sqlite3");
    let first_runtime = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let initial = first_runtime
        .get_or_create_default_user_model(ModelScope::OwnerGlobal)
        .await
        .unwrap();
    first_runtime
        .set_user_model_controls(
            CommandId::new(),
            initial.model,
            initial.scope.clone(),
            initial.state_revision,
            LearningControls::new(true, true),
        )
        .await
        .unwrap();
    first_runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();

    let reopened = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let current = reopened
        .get_or_create_default_user_model(ModelScope::OwnerGlobal)
        .await
        .unwrap();

    assert_eq!(current.model, initial.model);
    assert!(current.controls.learn_enabled());
    assert!(current.controls.use_enabled());
    assert_eq!(
        current.state_revision,
        initial.state_revision.next().unwrap()
    );
    reopened
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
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

struct ImportFixture {
    _directory: tempfile::TempDir,
    runtime: Runtime,
    model: UserModelId,
    scope: ModelScope,
    source_path: std::path::PathBuf,
    expected_state: ModelStateRevision,
    preview: hull_runtime::ImportPreview,
    selection: hull_runtime::ImportAdoptionSelection,
}

async fn prepare_import_fixture() -> ImportFixture {
    let directory = tempfile::tempdir().unwrap();
    let source_path = directory.path().join("decisions.jsonl");
    std::fs::write(
        &source_path,
        concat!(
            "{\"schema_version\":1,\"decision_id\":\"keep-choice\",\"situation\":\"A change is risky\",\"options\":[\"keep\",\"replace\"],\"selection_or_correction\":\"keep\"}\n",
            "{\"schema_version\":1,\"decision_id\":\"ask-first\",\"situation\":\"A deletion is proposed\",\"options\":[\"delete\",\"ask\"],\"selection_or_correction\":\"ask\"}\n"
        ),
    )
    .unwrap();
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
    runtime
        .set_user_model_controls(
            CommandId::new(),
            model,
            scope.clone(),
            initial.state_revision,
            LearningControls::new(true, false),
        )
        .await
        .unwrap();
    let enabled = runtime
        .user_model_snapshot(model, scope.clone())
        .await
        .unwrap();
    let preview = runtime
        .preview_user_model_import(vec![source_path.clone()])
        .await
        .unwrap();
    let permission = SourcePermissions::new(true, false);
    let selection =
        hull_runtime::ImportAdoptionSelection::new(0, vec!["keep-choice".to_owned()], permission);
    ImportFixture {
        _directory: directory,
        runtime,
        model,
        scope,
        source_path,
        expected_state: enabled.state_revision,
        preview,
        selection,
    }
}

#[tokio::test]
async fn adopted_imports_keep_attribution_and_deduplicate_reimported_evidence() {
    let fixture = prepare_import_fixture().await;
    let receipt = fixture
        .runtime
        .adopt_user_model_import(
            CommandId::new(),
            fixture.model,
            fixture.scope.clone(),
            fixture.expected_state,
            vec![fixture.source_path.clone()],
            fixture.preview.clone(),
            vec![fixture.selection.clone()],
        )
        .await
        .unwrap();
    assert!(receipt.first_cursor.is_some());
    let adopted = fixture
        .runtime
        .user_model_evidence_page(fixture.model, fixture.scope.clone(), None, 10, 16 * 1024)
        .await
        .unwrap();
    assert_eq!(adopted.episodes.len(), 1);
    assert_eq!(
        adopted.episodes[0].trust(),
        hull_core::EvidenceTrust::ImportedAttributed
    );
    assert_eq!(adopted.episodes[0].actor(), Actor::System);
    assert_eq!(adopted.episodes[0].selection_or_correction(), "keep");

    let current = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap();
    let fresh_preview = fixture
        .runtime
        .preview_user_model_import(vec![fixture.source_path.clone()])
        .await
        .unwrap();
    let duplicate = fixture
        .runtime
        .adopt_user_model_import(
            CommandId::new(),
            fixture.model,
            fixture.scope.clone(),
            current.state_revision,
            vec![fixture.source_path],
            fresh_preview,
            vec![fixture.selection],
        )
        .await
        .unwrap();
    assert!(duplicate.first_cursor.is_none());
    let after_reimport = fixture
        .runtime
        .user_model_evidence_page(fixture.model, fixture.scope, None, 10, 16 * 1024)
        .await
        .unwrap();
    assert_eq!(after_reimport.episodes.len(), 1);
}

#[tokio::test]
async fn import_command_replay_is_idempotent_and_pins_its_selection() {
    let fixture = prepare_import_fixture().await;
    let command = CommandId::new();
    let receipt = fixture
        .runtime
        .adopt_user_model_import(
            command,
            fixture.model,
            fixture.scope.clone(),
            fixture.expected_state,
            vec![fixture.source_path.clone()],
            fixture.preview.clone(),
            vec![fixture.selection.clone()],
        )
        .await
        .unwrap();
    let exact_replay = fixture
        .runtime
        .adopt_user_model_import(
            command,
            fixture.model,
            fixture.scope.clone(),
            fixture.expected_state,
            vec![fixture.source_path.clone()],
            fixture.preview.clone(),
            vec![fixture.selection.clone()],
        )
        .await
        .unwrap();
    assert_eq!(exact_replay, receipt);

    let changed_replay = fixture
        .runtime
        .adopt_user_model_import(
            command,
            fixture.model,
            fixture.scope,
            fixture.expected_state,
            vec![fixture.source_path],
            fixture.preview,
            vec![hull_runtime::ImportAdoptionSelection::new(
                0,
                vec!["ask-first".to_owned()],
                SourcePermissions::new(true, false),
            )],
        )
        .await;
    assert!(matches!(
        changed_replay,
        Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
    ));
}

#[tokio::test]
async fn changed_and_plain_text_sources_are_rejected_before_adoption() {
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
    let permissions = SourcePermissions::new(true, false);
    let text_path = directory.path().join("notes.md");
    fs::write(&text_path, "Prefer reversible changes.").unwrap();
    let text_preview = runtime
        .preview_user_model_import(vec![text_path.clone()])
        .await
        .unwrap();
    let text_error = adopt_preview(
        &runtime,
        model,
        scope.clone(),
        text_path,
        text_preview,
        "candidate-1",
        permissions.clone(),
    )
    .await;
    assert!(matches!(
        text_error,
        Err(RuntimeError::UserModelImport(
            hull_runtime::ImportParseError::NotAdoptable
        ))
    ));

    let jsonl_path = directory.path().join("decisions.jsonl");
    fs::write(&jsonl_path, decision_jsonl("keep")).unwrap();
    let preview = runtime
        .preview_user_model_import(vec![jsonl_path.clone()])
        .await
        .unwrap();
    fs::write(&jsonl_path, decision_jsonl("replace")).unwrap();
    let changed_error = adopt_preview(
        &runtime,
        model,
        scope.clone(),
        jsonl_path,
        preview,
        "d1",
        permissions,
    )
    .await;
    assert!(matches!(
        changed_error,
        Err(RuntimeError::UserModelImport(
            hull_runtime::ImportParseError::ChangedSincePreview
        ))
    ));
    let snapshot = runtime
        .user_model_snapshot(model, scope.clone())
        .await
        .unwrap();
    assert_eq!(snapshot.evidence_cursor.get(), 0);
    assert_eq!(
        runtime
            .user_model_sources_page(model, scope, None, 10)
            .await
            .unwrap()
            .sources
            .len(),
        0
    );
}

async fn adopt_preview(
    runtime: &Runtime,
    model: UserModelId,
    scope: ModelScope,
    path: std::path::PathBuf,
    preview: hull_runtime::ImportPreview,
    candidate_id: &str,
    permissions: SourcePermissions,
) -> Result<hull_store::CommitReceipt, RuntimeError> {
    runtime
        .adopt_user_model_import(
            CommandId::new(),
            model,
            scope,
            ModelStateRevision::new(0),
            vec![path],
            preview,
            vec![hull_runtime::ImportAdoptionSelection::new(
                0,
                vec![candidate_id.to_owned()],
                permissions,
            )],
        )
        .await
}

fn decision_jsonl(selection: &str) -> String {
    format!(
        "{{\"schema_version\":1,\"decision_id\":\"d1\",\"situation\":\"Keep or replace?\",\"selection_or_correction\":\"{selection}\"}}\n"
    )
}

#[test]
fn imported_evidence_batch_rolls_back_all_new_rows_after_a_late_identity_conflict() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("user-model.sqlite3")).unwrap();
    let model = UserModelId::new();
    let scope = ModelScope::OwnerGlobal;
    store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model,
            scope: scope.clone(),
            expected_state: ModelStateRevision::new(0),
            controls: LearningControls::new(true, false),
        })
        .unwrap();
    let original = imported_batch(&scope, "seed", EvidenceEpisodeId::new());
    let colliding_episode = original.episodes[0].id();
    store
        .adopt_imported_evidence(AdoptImportedEvidenceInput {
            command_id: CommandId::new(),
            model,
            scope: scope.clone(),
            expected_state: ModelStateRevision::new(1),
            sources: vec![original],
        })
        .unwrap();

    let result = store.adopt_imported_evidence(AdoptImportedEvidenceInput {
        command_id: CommandId::new(),
        model,
        scope: scope.clone(),
        expected_state: ModelStateRevision::new(2),
        sources: vec![
            imported_batch(&scope, "first-new", EvidenceEpisodeId::new()),
            imported_batch(&scope, "second-new", colliding_episode),
        ],
    });
    assert!(matches!(result, Err(StoreError::CommandPayloadConflict)));
    let after = store.user_model_snapshot(model, scope.clone()).unwrap();
    assert_eq!(after.evidence_cursor.get(), 1);
    let sources = store.model_sources_page(model, scope, None, 10).unwrap();
    assert_eq!(sources.sources.len(), 1);
}

fn imported_batch(
    scope: &ModelScope,
    label: &str,
    episode_id: EvidenceEpisodeId,
) -> ImportedEvidenceSource {
    let source_id = ModelSourceId::new();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new(format!("imports/{label}")).unwrap(),
        hull_core::ContentHash::sha256(label.as_bytes()),
    );
    let source = ModelSource::new(
        source_id,
        scope.clone(),
        source_revision.clone(),
        "decision-jsonl-v1".to_owned(),
        SourcePermissions::new(true, false),
        SourceStatus::Active,
        Timestamp::now(),
    )
    .unwrap();
    let episode = EvidenceEpisode::new_imported_attributed(EvidenceEpisodeInput {
        id: episode_id,
        source: source_id,
        source_revision,
        origin_event: None,
        dedup_key: format!("{label}-decision"),
        scope: scope.clone(),
        actor: Actor::System,
        trust: EvidenceTrust::ImportedAttributed,
        situation: "Choose a safe course".to_owned(),
        options: vec!["continue".to_owned(), "stop".to_owned()],
        selection_or_correction: "stop".to_owned(),
        rationale: None,
        supersedes: None,
        occurred_at: None,
        recorded_at: Timestamp::now(),
    })
    .unwrap();
    ImportedEvidenceSource {
        source,
        episodes: vec![episode],
    }
}

#[tokio::test]
async fn ingestion_records_only_manual_answers_and_replay_does_not_duplicate_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Box::pin(ingestion_fixture(&directory)).await;

    let automatic_answer = answer_payload(
        &fixture.automatic,
        Actor::System,
        hull_core::AnswerOrigin::Automatic {
            delegating_authority: Actor::User,
        },
    );
    assert!(matches!(
        fixture
            .runtime
            .submit(RuntimeCommand::AnswerDecision(automatic_answer.clone()))
            .await,
        Err(RuntimeError::Store(StoreError::AutonomyNotEnabled))
    ));
    fixture
        .runtime
        .submit(RuntimeCommand::AnswerDecision(answer_payload(
            &fixture.manual,
            Actor::User,
            hull_core::AnswerOrigin::Manual,
        )))
        .await
        .unwrap();
    let policy = fixture.runtime.away_policy().await.unwrap();
    fixture
        .runtime
        .set_presence(hull_core::SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: hull_core::PresenceMode::Away,
            interval: Some(hull_core::AwayIntervalId::new()),
        })
        .await
        .unwrap();
    fixture
        .runtime
        .submit(RuntimeCommand::AnswerDecision(automatic_answer))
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
async fn durable_cursor_ingests_only_answers_committed_after_source_registration() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Box::pin(ingestion_fixture(&directory)).await;
    let answer = answer_payload(
        &fixture.manual,
        Actor::User,
        hull_core::AnswerOrigin::Manual,
    );
    fixture
        .runtime
        .register_user_behavior_source(hull_store::RegisterModelSourceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: fixture.before_answers.state_revision,
            before_answer: Some(answer.answer.command),
            reactivate_removed: false,
            source: fixture.source.clone(),
        })
        .await
        .unwrap();
    let answer_receipt = fixture
        .runtime
        .submit(RuntimeCommand::AnswerDecision(answer))
        .await
        .unwrap();

    let expected_state = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap()
        .state_revision;
    let project = match fixture.scope {
        ModelScope::Project(project) => project,
        ModelScope::OwnerGlobal => unreachable!("ingestion fixture is project-scoped"),
    };
    let progress = fixture
        .runtime
        .ingest_user_behavior_from_cursor(
            CommandId::new(),
            fixture.model,
            ModelScope::Project(project),
            fixture.source.clone(),
            expected_state,
            100,
        )
        .await
        .unwrap();
    assert_eq!(progress.recorded, 1);
    assert_eq!(progress.next_cursor, answer_receipt.last_cursor.unwrap());

    let cursor = fixture
        .runtime
        .user_behavior_cursor(project, fixture.model, fixture.source.id())
        .await
        .unwrap();
    assert_eq!(cursor.checkpoint_cursor, progress.next_cursor);
    assert_eq!(cursor.checkpoint_revision, 1);
    let evidence = fixture
        .runtime
        .user_model_evidence_page(
            fixture.model,
            ModelScope::Project(project),
            None,
            10,
            16 * 1024,
        )
        .await
        .unwrap();
    assert_eq!(evidence.episodes.len(), 1);
    assert_eq!(evidence.episodes[0].selection_or_correction(), "keep");
}

#[tokio::test]
async fn direct_runtime_answer_registers_before_commit_and_replay_does_not_duplicate_learning() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Box::pin(ingestion_fixture(&directory)).await;
    let default_model = fixture
        .runtime
        .get_or_create_default_user_model(fixture.scope.clone())
        .await
        .unwrap();
    fixture
        .runtime
        .set_user_model_controls(
            CommandId::new(),
            default_model.model,
            default_model.scope.clone(),
            default_model.state_revision,
            LearningControls::new(true, false),
        )
        .await
        .unwrap();

    let answer = answer_payload(
        &fixture.manual,
        Actor::User,
        hull_core::AnswerOrigin::Manual,
    );
    fixture
        .runtime
        .submit(RuntimeCommand::AnswerDecision(answer.clone()))
        .await
        .unwrap();

    let sources = fixture
        .runtime
        .user_model_sources_page(default_model.model, fixture.scope.clone(), None, 10)
        .await
        .unwrap();
    assert_eq!(sources.sources.len(), 1);
    let evidence = fixture
        .runtime
        .user_model_evidence_page(
            default_model.model,
            fixture.scope.clone(),
            None,
            10,
            16 * 1024,
        )
        .await
        .unwrap();
    assert_eq!(evidence.episodes.len(), 1);

    let replay = fixture
        .runtime
        .answer_decision_with_learning(answer)
        .await
        .unwrap();
    assert_eq!(replay.learning, ManualAnswerLearningStatus::Drained);
    let replayed_evidence = fixture
        .runtime
        .user_model_evidence_page(default_model.model, fixture.scope, None, 10, 16 * 1024)
        .await
        .unwrap();
    assert_eq!(replayed_evidence.episodes.len(), 1);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn answer_learning_is_bounded_and_resumes_from_its_durable_cursor_after_restart() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Box::pin(ingestion_fixture(&directory)).await;
    let default_model = fixture
        .runtime
        .get_or_create_default_user_model(fixture.scope.clone())
        .await
        .unwrap();
    fixture
        .runtime
        .set_user_model_controls(
            CommandId::new(),
            default_model.model,
            default_model.scope.clone(),
            default_model.state_revision,
            LearningControls::new(true, false),
        )
        .await
        .unwrap();

    let first_answer = answer_payload(
        &fixture.manual,
        Actor::User,
        hull_core::AnswerOrigin::Manual,
    );
    let first = fixture
        .runtime
        .answer_decision_with_learning(first_answer)
        .await
        .unwrap();
    assert_eq!(first.learning, ManualAnswerLearningStatus::Drained);

    let project = fixture.manual.scope.project();
    for _ in 0..250 {
        fixture
            .runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat: SeatId::new(),
                name: "Unrelated event".into(),
                role: "worker".into(),
            })
            .await
            .unwrap();
    }

    let fixed_head = fixture.store.project_event_head(project).unwrap();
    fixture
        .runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: SeatId::new(),
            name: "Beyond fixed high-water".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let bounded_page = fixture
        .store
        .events_after_through(
            project,
            first.receipt.last_cursor.unwrap(),
            fixed_head,
            1_000,
        )
        .unwrap();
    assert!(
        bounded_page
            .events
            .iter()
            .all(|event| event.cursor <= fixed_head)
    );
    assert_eq!(bounded_page.next_cursor, fixed_head);

    let future_high_water = fixture
        .store
        .project_event_head(project)
        .unwrap()
        .next()
        .expect("the test journal head is below the cursor limit");
    assert!(matches!(
        fixture.store.events_after_through(
            project,
            first.receipt.last_cursor.unwrap(),
            future_high_water,
            1_000,
        ),
        Err(hull_store::StoreError::RevisionConflict)
    ));

    let connection =
        rusqlite::Connection::open(directory.path().join("user-model.sqlite3")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER hold_learning_cursor
             BEFORE UPDATE OF checkpoint_cursor ON user_behavior_cursors
             WHEN NEW.checkpoint_cursor > OLD.checkpoint_cursor
             BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();

    let second_answer = answer_payload(
        &fixture.automatic,
        Actor::User,
        hull_core::AnswerOrigin::Manual,
    );
    let second = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        fixture.runtime.answer_decision_with_learning(second_answer),
    )
    .await
    .expect("answer submission must not wait for persistent cursor conflicts")
    .unwrap();
    assert_eq!(second.learning, ManualAnswerLearningStatus::Unavailable);

    let answer_cursor = second.receipt.last_cursor.unwrap();
    let registration = fixture
        .runtime
        .prepare_manual_answer_learning(project, CommandId::new())
        .await
        .unwrap()
        .unwrap();
    let cursor = fixture
        .runtime
        .user_behavior_cursor(project, default_model.model, registration.source.id())
        .await
        .unwrap();
    assert!(cursor.checkpoint_cursor < answer_cursor);
    let initial_checkpoint = cursor.checkpoint_cursor;
    connection
        .execute_batch("DROP TRIGGER hold_learning_cursor;")
        .unwrap();
    let model = default_model.model;
    let source_id = registration.source.id();
    let scope = fixture.scope.clone();
    drop(connection);
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(fixture);

    let reopened = Runtime::new(
        Store::open(directory.path().join("user-model.sqlite3")).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let fault_connection =
        rusqlite::Connection::open(directory.path().join("user-model.sqlite3")).unwrap();
    fault_connection
        .execute_batch("ALTER TABLE events RENAME TO events_retry_fault;")
        .unwrap();
    let clock = Arc::new(RetrySignalClock::default());
    reopened
        .start_routine_scheduler_with_clock(clock.clone())
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        clock.first_retry_started.notified(),
    )
    .await
    .expect("head-read failure should schedule an idle-scheduler retry");
    fault_connection
        .execute_batch("ALTER TABLE events_retry_fault RENAME TO events;")
        .unwrap();
    clock.release_first_retry.notify_one();

    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        clock.second_retry_started.notified(),
    )
    .await
    .expect("bounded recovery should schedule another retry while backlog remains");
    let cursor = reopened
        .user_behavior_cursor(project, model, source_id)
        .await
        .unwrap();
    assert!(
        cursor.checkpoint_cursor > initial_checkpoint && cursor.checkpoint_cursor < answer_cursor,
        "one bounded recovery scan should advance the cursor but leave backlog for the next retry"
    );
    clock.release_second_retry.notify_one();

    let mut resumed = false;
    for _ in 0..100 {
        let cursor = reopened
            .user_behavior_cursor(project, model, source_id)
            .await
            .unwrap();
        if cursor.checkpoint_cursor >= answer_cursor {
            resumed = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        resumed,
        "startup scheduler should resume the persisted cursor"
    );

    let evidence = reopened
        .user_model_evidence_page(model, scope, None, 10, 16 * 1024)
        .await
        .unwrap();
    assert_eq!(evidence.episodes.len(), 2);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn failed_learning_registration_is_reported_without_blocking_manual_answer() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Box::pin(ingestion_fixture(&directory)).await;
    let default_model = fixture
        .runtime
        .get_or_create_default_user_model(fixture.scope.clone())
        .await
        .unwrap();
    fixture
        .runtime
        .set_user_model_controls(
            CommandId::new(),
            default_model.model,
            default_model.scope.clone(),
            default_model.state_revision,
            LearningControls::new(true, false),
        )
        .await
        .unwrap();

    let connection =
        rusqlite::Connection::open(directory.path().join("user-model.sqlite3")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER reject_learning_source
             BEFORE INSERT ON user_model_sources
             BEGIN SELECT RAISE(FAIL, 'fixture rejects learning registration'); END;",
        )
        .unwrap();
    drop(connection);

    let answer = answer_payload(
        &fixture.manual,
        Actor::User,
        hull_core::AnswerOrigin::Manual,
    );
    let submission = fixture
        .runtime
        .answer_decision_with_learning(answer)
        .await
        .unwrap();
    assert_eq!(submission.learning, ManualAnswerLearningStatus::Unavailable);

    let project = fixture.manual.scope.project();
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let decision = fixture
        .runtime
        .get_decision(&context, project, fixture.manual.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(decision.request.state, DecisionState::Answered);
}

#[tokio::test]
async fn owner_correction_appends_explicit_evidence_without_rewriting_the_observed_choice() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Box::pin(ingestion_fixture(&directory)).await;
    fixture
        .runtime
        .submit(RuntimeCommand::AnswerDecision(answer_payload(
            &fixture.manual,
            Actor::User,
            hull_core::AnswerOrigin::Manual,
        )))
        .await
        .unwrap();
    let ingested = fixture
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
    let before = fixture
        .runtime
        .user_model_evidence_page(fixture.model, fixture.scope.clone(), None, 10, 16 * 1024)
        .await
        .unwrap();
    let original = before.episodes[0].clone();
    let command_id = CommandId::new();
    let correction = EvidenceEpisode::new(EvidenceEpisodeInput {
        id: EvidenceEpisodeId::new(),
        source: fixture.source.id(),
        source_revision: fixture.source.revision().clone(),
        origin_event: None,
        dedup_key: format!("correction-{command_id}"),
        scope: fixture.scope.clone(),
        actor: Actor::User,
        trust: EvidenceTrust::ExplicitUser,
        situation: original.situation().to_owned(),
        options: original.options().to_vec(),
        selection_or_correction: "replace is correct after all".to_owned(),
        rationale: Some("I corrected the earlier answer".to_owned()),
        supersedes: Some(original.id()),
        occurred_at: None,
        recorded_at: Timestamp::now(),
    })
    .unwrap();
    let input = hull_runtime::CorrectUserModelEvidenceInput {
        command_id,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state: ingested.state_revision,
        source: fixture.source.clone(),
        episode: correction,
    };

    let receipt = fixture
        .runtime
        .correct_user_model(input.clone())
        .await
        .unwrap();
    assert_eq!(receipt.command_id, command_id);
    let replay = fixture.runtime.correct_user_model(input).await.unwrap();
    assert_eq!(replay, receipt);

    assert_changed_correction_payload_conflicts(
        &fixture,
        &original,
        command_id,
        ingested.state_revision,
    )
    .await;

    let after = fixture
        .runtime
        .user_model_evidence_page(fixture.model, fixture.scope.clone(), None, 10, 16 * 1024)
        .await
        .unwrap();
    assert_eq!(after.episodes.len(), 2);
    assert_eq!(after.episodes[0], original);
    let recorded_correction = &after.episodes[1];
    assert_eq!(recorded_correction.actor(), Actor::User);
    assert_eq!(recorded_correction.trust(), EvidenceTrust::ExplicitUser);
    assert_eq!(recorded_correction.origin_event(), None);
    assert_eq!(recorded_correction.supersedes(), Some(original.id()));
    assert_eq!(recorded_correction.source(), original.source());
    assert_eq!(after.high_water.get(), before.high_water.get() + 1);
    assert_correction_event(&fixture, recorded_correction.id(), original.id());
}

async fn assert_changed_correction_payload_conflicts(
    fixture: &IngestionFixture,
    original: &EvidenceEpisode,
    command_id: CommandId,
    expected_state: hull_core::ModelStateRevision,
) {
    let changed_episode = EvidenceEpisode::new(EvidenceEpisodeInput {
        id: EvidenceEpisodeId::new(),
        source: fixture.source.id(),
        source_revision: fixture.source.revision().clone(),
        origin_event: None,
        dedup_key: format!("changed-correction-{command_id}"),
        scope: fixture.scope.clone(),
        actor: Actor::User,
        trust: EvidenceTrust::ExplicitUser,
        situation: original.situation().to_owned(),
        options: original.options().to_vec(),
        selection_or_correction: "a different correction".to_owned(),
        rationale: None,
        supersedes: Some(original.id()),
        occurred_at: None,
        recorded_at: Timestamp::now(),
    })
    .unwrap();
    let conflict = fixture
        .runtime
        .correct_user_model(hull_runtime::CorrectUserModelEvidenceInput {
            command_id,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state,
            source: fixture.source.clone(),
            episode: changed_episode,
        })
        .await;
    assert!(matches!(
        conflict,
        Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
    ));
}

fn assert_correction_event(
    fixture: &IngestionFixture,
    corrected: EvidenceEpisodeId,
    superseded: EvidenceEpisodeId,
) {
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("ingestion fixture is project scoped"),
    };
    let journal = fixture
        .store
        .events_after(project, fixture.before_answers.event_cursor, 100)
        .unwrap();
    assert!(journal.events.iter().any(|event| {
        matches!(
            &event.event,
            hull_core::DomainEvent::UserModelChanged { change }
                if change.actor == Actor::User
                    && matches!(
                        &change.event,
                        hull_core::UserModelEvent::EvidenceCorrected {
                            episode,
                            supersedes,
                            ..
                        } if *episode == corrected && *supersedes == superseded
                    )
        )
    }));
}

#[tokio::test]
async fn user_model_rewrite_uses_configured_route_without_disclosure_approval() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Box::pin(ingestion_fixture(&directory)).await;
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
#[allow(
    clippy::too_many_lines,
    reason = "This acceptance journey verifies generation, bounded Inbox projection, replay, and exact manual acceptance together."
)]
async fn proposal_uses_configured_route_without_disclosure_approval() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Box::pin(ingestion_fixture(&directory)).await;
    let (project, task, _) = prepare_rewrite(&fixture).await;
    let rewrite = fixture
        .runtime
        .rewrite_user_model(rewrite_input(
            &fixture,
            project,
            task,
            fixture
                .runtime
                .user_model_snapshot(fixture.model, fixture.scope.clone())
                .await
                .unwrap()
                .state_revision,
        ))
        .await
        .unwrap();
    let snapshot = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap();
    let evidence = fixture
        .runtime
        .user_model_evidence_page(fixture.model, fixture.scope.clone(), None, 10, 16 * 1024)
        .await
        .unwrap();
    let project = match fixture.scope {
        ModelScope::Project(project) => project,
        ModelScope::OwnerGlobal => unreachable!("fixture is project scoped"),
    };
    assert_eq!(
        snapshot.active_revision.as_ref().unwrap().id(),
        rewrite.revision.id()
    );
    let key = proposal_replay_key(&fixture, project, &snapshot, evidence.episodes[0].id());
    let input = GenerateDecisionProposalInput {
        context: DecisionReadContext::for_local_user(vec![project]).unwrap(),
        replay_key: key,
        task,
        owner: fixture.requester,
    };
    let before_streams = fixture.streams.load(Ordering::SeqCst);
    let receipt = Box::pin(fixture.runtime.generate_decision_proposal(input.clone()))
        .await
        .unwrap();
    let after_generation = fixture.streams.load(Ordering::SeqCst);
    assert_eq!(after_generation, before_streams + 1);
    assert_eq!(
        receipt.proposal.confidence,
        ModelProposalConfidence::Unevaluated
    );
    assert!(matches!(
        receipt.proposal.content,
        hull_core::ModelProposalContent::Suggested(_)
    ));

    let inbox = input.context.clone();
    let waiting = fixture
        .runtime
        .decision_inbox_page(
            &inbox,
            hull_store::DecisionInboxFilter::WaitingOnYou,
            None,
            20,
        )
        .await
        .unwrap();
    let snapshot_row = waiting
        .decisions
        .iter()
        .find(|row| row.request.id == fixture.automatic.id)
        .unwrap();
    assert_eq!(snapshot_row.request.state, DecisionState::Open);
    assert_eq!(
        snapshot_row.model_proposal.as_ref().unwrap().pin(),
        receipt.proposal.pin()
    );

    let replay = Box::pin(fixture.runtime.generate_decision_proposal(input))
        .await
        .unwrap();
    assert_eq!(replay.proposal.id, receipt.proposal.id);
    assert_eq!(fixture.streams.load(Ordering::SeqCst), after_generation);

    let suggested = match &receipt.proposal.content {
        hull_core::ModelProposalContent::Suggested(answer) => answer,
        hull_core::ModelProposalContent::Abstained { .. } => panic!("fixture should suggest"),
    };
    fixture
        .runtime
        .submit(RuntimeCommand::AnswerDecision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: fixture.automatic.id,
                expected_revision: DecisionRevision::new(2).unwrap(),
                command: CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: suggested.option,
                payload: suggested.payload.clone(),
                proposal: None,
                model_proposal: Some(receipt.proposal.pin()),
                note: None,
            },
            fence: None,
            continuation_wake: None,
        }))
        .await
        .unwrap();
    let answered = fixture
        .runtime
        .decision_inbox_page(&inbox, hull_store::DecisionInboxFilter::Answered, None, 20)
        .await
        .unwrap();
    let row = answered
        .decisions
        .iter()
        .find(|row| row.request.id == fixture.automatic.id)
        .unwrap();
    assert!(matches!(
        row.model_proposal.as_ref().unwrap().status,
        hull_core::ModelProposalStatus::Accepted { .. }
    ));
}

#[tokio::test]
async fn stale_proposal_remains_visible_and_free_form_answer_does_not_need_model() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Box::pin(ingestion_fixture(&directory)).await;
    let (project, task, _) = prepare_rewrite(&fixture).await;
    let current = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap();
    fixture
        .runtime
        .rewrite_user_model(rewrite_input(
            &fixture,
            project,
            task,
            current.state_revision,
        ))
        .await
        .unwrap();
    let current = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap();
    let evidence = fixture
        .runtime
        .user_model_evidence_page(fixture.model, fixture.scope.clone(), None, 10, 16 * 1024)
        .await
        .unwrap();
    let key = proposal_replay_key(&fixture, project, &current, evidence.episodes[0].id());
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    Box::pin(
        fixture
            .runtime
            .generate_decision_proposal(GenerateDecisionProposalInput {
                context: context.clone(),
                replay_key: key,
                task,
                owner: fixture.requester,
            }),
    )
    .await
    .unwrap();
    let before = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap();
    fixture
        .runtime
        .set_user_model_controls(
            CommandId::new(),
            fixture.model,
            fixture.scope.clone(),
            before.state_revision,
            LearningControls::new(false, false),
        )
        .await
        .unwrap();

    let waiting = fixture
        .runtime
        .decision_inbox_page(
            &context,
            hull_store::DecisionInboxFilter::WaitingOnYou,
            None,
            20,
        )
        .await
        .unwrap();
    let row = waiting
        .decisions
        .iter()
        .find(|row| row.request.id == fixture.automatic.id)
        .unwrap();
    assert!(matches!(
        row.model_proposal.as_ref().unwrap().status,
        hull_core::ModelProposalStatus::Invalidated { .. }
    ));
    assert_eq!(row.request.state, DecisionState::Open);

    fixture
        .runtime
        .submit(RuntimeCommand::AnswerDecision(answer_payload(
            &fixture.automatic,
            Actor::User,
            hull_core::AnswerOrigin::Manual,
        )))
        .await
        .unwrap();
}

#[tokio::test]
async fn rejected_proposal_stays_terminal_when_transition_is_replayed() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Box::pin(ingestion_fixture(&directory)).await;
    let (project, task, expected_state) = prepare_rewrite(&fixture).await;
    fixture
        .runtime
        .rewrite_user_model(rewrite_input(&fixture, project, task, expected_state))
        .await
        .unwrap();
    let snapshot = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap();
    let evidence = fixture
        .runtime
        .user_model_evidence_page(fixture.model, fixture.scope.clone(), None, 10, 16 * 1024)
        .await
        .unwrap();
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let generated = Box::pin(fixture.runtime.generate_decision_proposal(
        GenerateDecisionProposalInput {
            context,
            replay_key: proposal_replay_key(
                &fixture,
                project,
                &snapshot,
                evidence.episodes[0].id(),
            ),
            task,
            owner: fixture.requester,
        },
    ))
    .await
    .unwrap();
    let transition = TransitionDecisionProposalInput {
        command_id: CommandId::new(),
        decision: fixture.automatic.id,
        expected_request_revision: DecisionRevision::new(2).unwrap(),
        expected_proposal: generated.proposal.pin(),
        at: Timestamp::now(),
        transition: hull_store::ProposalTerminalTransition::Reject,
    };

    let rejected = fixture
        .runtime
        .transition_decision_proposal(transition.clone())
        .await
        .unwrap();
    assert!(matches!(
        rejected.proposal.status,
        hull_core::ModelProposalStatus::Rejected { .. }
    ));
    let replay = fixture
        .runtime
        .transition_decision_proposal(transition)
        .await
        .unwrap();
    assert_eq!(replay.proposal, rejected.proposal);
}

#[tokio::test]
async fn runtime_forget_source_purges_model_content_and_survives_restart() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("user-model.sqlite3");
    let fixture = Box::pin(ingestion_fixture(&directory)).await;
    let (project, task, expected_state) = prepare_rewrite(&fixture).await;
    fixture
        .runtime
        .rewrite_user_model(rewrite_input(&fixture, project, task, expected_state))
        .await
        .unwrap();

    let before = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap();
    assert!(before.active_revision.is_some());
    assert_eq!(
        fixture
            .runtime
            .user_model_evidence_page(fixture.model, fixture.scope.clone(), None, 10, 16 * 1024,)
            .await
            .unwrap()
            .episodes
            .len(),
        1
    );

    let receipt = fixture
        .runtime
        .remove_user_model_source(hull_runtime::RemoveModelSourceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: before.state_revision,
            source: fixture.source.id(),
        })
        .await
        .unwrap();
    assert!(receipt.first_cursor.is_some());
    let after = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap();
    assert!(after.state_revision > before.state_revision);
    assert!(after.active_revision.is_none());
    assert_eq!(
        fixture
            .runtime
            .user_model_evidence_page(fixture.model, fixture.scope.clone(), None, 10, 16 * 1024,)
            .await
            .unwrap()
            .episodes
            .len(),
        0
    );
    fixture
        .runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    drop(fixture.store);

    let reopened = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let persisted = reopened
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap();
    assert_eq!(persisted.state_revision, after.state_revision);
    assert!(persisted.active_revision.is_none());
    assert_eq!(
        reopened
            .user_model_evidence_page(fixture.model, fixture.scope, None, 10, 16 * 1024)
            .await
            .unwrap()
            .episodes
            .len(),
        0
    );
    reopened
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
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

fn proposal_replay_key(
    fixture: &IngestionFixture,
    project: ProjectId,
    snapshot: &hull_store::UserModelSnapshot,
    evidence: EvidenceEpisodeId,
) -> ModelProposalReplayKey {
    ModelProposalReplayKey {
        proposal_id: UserModelProposalId::new(),
        proposal_command: CommandId::new(),
        generation_command: CommandId::new(),
        decision: fixture.automatic.id,
        project,
        request_revision: DecisionRevision::new(2).unwrap(),
        expected_proposal: None,
        model: fixture.model,
        scope: ModelScope::Project(project),
        model_state: snapshot.state_revision,
        model_revision: snapshot.active_revision.as_ref().unwrap().id(),
        evidence_cursor: snapshot.evidence_cursor,
        source_set_revision: snapshot.source_set_revision,
        sources: vec![fixture.source.id()],
        evidence: vec![evidence],
        generation_run: RunId::new(),
        generation_attempt: AttemptId::new(),
        route: fixture.route.as_str().to_owned(),
        route_source: fixture.route_source.clone(),
        created_at: Timestamp::now(),
        expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1)),
    }
}

struct IngestionFixture {
    store: Store,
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
    Box::pin(seeded_ingestion_fixture(
        directory,
        store,
        runtime,
        route,
        route_source,
        saw_text_only_low_effort,
        streams,
    ))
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

    let automatic = Box::pin(create_routed_decision(&runtime, &store, project, requester)).await;
    let manual = Box::pin(create_routed_decision(&runtime, &store, project, requester)).await;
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
        SourcePermissions::new(true, true),
        SourceStatus::Active,
        Timestamp::from_utc(chrono::Utc::now()),
    )
    .unwrap();
    IngestionFixture {
        store,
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

fn routed_decision_request(
    project: ProjectId,
    requester: SeatId,
    task: TaskId,
    item: QueueItemId,
    generation: hull_core::Generation,
    now: Timestamp,
) -> DecisionRequest {
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at: now,
        origin: DecisionOrigin {
            task: Some(task),
            obligation: Some(item),
            requester,
            requester_generation: generation,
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
        review_links: Vec::new(),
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
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            requester,
            "user-model-ingestion-test",
            Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let request = routed_decision_request(project, requester, task, item, fence.generation, now);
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
    operation.complete_without_generation(store).unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    store
        .release_owner(fence, "user-model-ingestion-test", &operation.as_ref())
        .unwrap();
    operation.complete_without_generation(store).unwrap();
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
            model_proposal: None,
            note: None,
        },
        fence: None,
        continuation_wake: None,
    }
}
