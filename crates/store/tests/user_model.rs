use hull_core::{
    Actor, AttemptId, AttemptRouteSnapshot, AttemptState, BeliefUncertainty, CommandId,
    ConditionalBelief, ConditionalBeliefInput, ContentHash, DecisionHopState, DecisionOption,
    DecisionOptionId, DecisionRequest, DecisionResponseKind, DecisionUrgency, EventCursor,
    EvidenceCursor, EvidenceEpisode, EvidenceEpisodeId, EvidenceEpisodeInput, EvidenceTrust,
    LearningControls, ModelDimension, ModelRevision, ModelScope, ModelSource, ModelSourceId,
    ModelStateRevision, ProjectId, ProjectRelativePath, RunContext, RunId, RunState, Scope, SeatId,
    SourcePermissions, SourceRevision, SourceStatus, Timestamp, UserModelId, UserModelRevision,
    UserModelRevisionId, UserModelRevisionInput,
};
use hull_store::{
    AdvanceDecisionRouteInput, AdvanceUserBehaviorCursorInput, AnswerDecisionInput,
    CURRENT_SCHEMA_VERSION, CreateDecisionInput, RecordEvidenceInput, RegisterModelSourceInput,
    RemoveModelSourceInput, ReplaceUserModelInput, SetLearningControlsInput, Store, StoreError,
};
use std::cell::RefCell;
use tempfile::TempDir;

struct Fixture {
    directory: TempDir,
    database: std::path::PathBuf,
    store: Store,
    scope: ModelScope,
    model: UserModelId,
    answer_command: CommandId,
    origin_event: hull_core::EventId,
    non_choice_event: hull_core::EventId,
    operations: RefCell<Vec<hull_store::ProjectOperationPermit>>,
}

#[allow(
    clippy::too_many_lines,
    reason = "The fixture builds the durable model, source, run, and authorization graph shared by acceptance scenarios."
)]
fn fixture() -> Fixture {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("user-model.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "M1 user model")
        .unwrap();
    let non_choice_event = store
        .events_after(project, EventCursor::new(0), 10)
        .unwrap()
        .events
        .into_iter()
        .next()
        .unwrap()
        .id;
    let requester = SeatId::new();
    store
        .create_seat(
            CommandId::new(),
            project,
            requester,
            "Evidence requester",
            "worker",
        )
        .unwrap();
    let fence = super::test_acquire_owner(
        &store,
        project,
        requester,
        "m1-evidence-fixture",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap()
    .fence;
    let decision = hull_core::DecisionId::new();
    let option = DecisionOptionId::new();
    let now = Timestamp::now();
    let request = DecisionRequest {
        id: decision,
        revision: hull_core::DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at: now,
        origin: hull_core::DecisionOrigin {
            task: None,
            obligation: None,
            requester,
            requester_generation: fence.generation,
        },
        route: vec![
            hull_core::DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            hull_core::DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: hull_core::DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: hull_core::BlockedWorkContext {
            count: 0,
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: hull_core::DecisionQuestionKind::Choose,
        question: "Which preference should be recorded?".to_owned(),
        response_options: vec![DecisionOption {
            id: option,
            response: DecisionResponseKind::Choose,
            label: "Prefer option A".to_owned(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    };
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: hull_core::DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            fence: Some(fence),
            user_override_reason: None,
        })
        .unwrap();
    let answer_command = CommandId::new();
    store
        .answer_decision(AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision,
                expected_revision: hull_core::DecisionRevision::new(2).unwrap(),
                command: answer_command,
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option,
                payload: hull_core::DecisionResponsePayload::Choose {
                    value: hull_core::DecisionValue::Text("Option A".to_owned()),
                },
                proposal: None,
                model_proposal: None,
                note: None,
            },
            fence: None,
            continuation_wake: None,
        })
        .unwrap();
    let origin_event = store
        .events_after(project, EventCursor::new(0), 100)
        .unwrap()
        .events
        .into_iter()
        .find(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::DecisionAnswered { ref answer, .. }
                    if answer.decision == decision
            )
        })
        .unwrap()
        .id;
    Fixture {
        directory,
        database,
        store,
        scope: ModelScope::Project(project),
        model: UserModelId::new(),
        answer_command,
        origin_event,
        non_choice_event,
        operations: RefCell::new(Vec::new()),
    }
}

fn journal_head(store: &Store, project: ProjectId) -> EventCursor {
    store
        .events_after(project, EventCursor::new(0), 100)
        .unwrap()
        .next_cursor
}

fn source(fixture: &Fixture, id: ModelSourceId) -> ModelSource {
    ModelSource::new(
        id,
        fixture.scope.clone(),
        SourceRevision::new(
            ProjectRelativePath::new("notes/preferences.md").unwrap(),
            ContentHash::sha256(b"source bytes"),
        ),
        "parser-v1".to_owned(),
        SourcePermissions::new(true, true),
        SourceStatus::Active,
        Timestamp::now(),
    )
    .unwrap()
}

fn episode(fixture: &Fixture, source: &ModelSource, dedup_key: &str) -> EvidenceEpisode {
    episode_from_origin(fixture, source, dedup_key, fixture.origin_event)
}

fn episode_from_origin(
    fixture: &Fixture,
    source: &ModelSource,
    dedup_key: &str,
    origin_event: hull_core::EventId,
) -> EvidenceEpisode {
    episode_with_selection(fixture, source, dedup_key, origin_event, "Option A")
}

fn episode_with_selection(
    fixture: &Fixture,
    source: &ModelSource,
    dedup_key: &str,
    origin_event: hull_core::EventId,
    selection: &str,
) -> EvidenceEpisode {
    EvidenceEpisode::new(EvidenceEpisodeInput {
        id: EvidenceEpisodeId::new(),
        source: source.id(),
        source_revision: source.revision().clone(),
        origin_event: Some(origin_event),
        dedup_key: dedup_key.to_owned(),
        scope: fixture.scope.clone(),
        actor: Actor::User,
        trust: EvidenceTrust::ExplicitUser,
        situation: "Choosing how to resolve a work item".to_owned(),
        options: vec!["Option A".to_owned(), "Option B".to_owned()],
        selection_or_correction: selection.to_owned(),
        rationale: Some("It is clearer".to_owned()),
        supersedes: None,
        occurred_at: None,
        recorded_at: Timestamp::now(),
    })
    .unwrap()
}

fn enable_learning(fixture: &Fixture) -> ModelStateRevision {
    fixture
        .store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: ModelStateRevision::new(0),
            controls: LearningControls::new(true, true),
        })
        .unwrap();
    ModelStateRevision::new(1)
}

fn register_source(
    fixture: &Fixture,
    source: &hull_core::ModelSource,
    expected_state: ModelStateRevision,
    before_answer: Option<CommandId>,
    reactivate_removed: bool,
) -> hull_store::CommitReceipt {
    fixture
        .store
        .register_model_source(RegisterModelSourceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state,
            before_answer,
            reactivate_removed,
            source: source.clone(),
        })
        .unwrap()
}

#[test]
fn source_registration_starts_at_head_and_reenable_moves_learning_floor() {
    let fixture = fixture();
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture is project-scoped"),
    };
    let initial_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    fixture
        .store
        .register_model_source(RegisterModelSourceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: initial_state,
            before_answer: None,
            reactivate_removed: false,
            source: source.clone(),
        })
        .unwrap();

    // The answer in this fixture predates registration, so its event is below the new floor.
    let registered = fixture
        .store
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    assert_eq!(registered.checkpoint_cursor, registered.enable_cursor);
    assert!(registered.checkpoint_cursor.get() > 0);

    let next_event = fixture
        .store
        .create_seat(
            CommandId::new(),
            project,
            SeatId::new(),
            "Cursor advance",
            "worker",
        )
        .unwrap()
        .last_cursor
        .unwrap();
    let advanced = fixture
        .store
        .advance_user_behavior_cursor(AdvanceUserBehaviorCursorInput {
            project,
            model: fixture.model,
            source: source.id(),
            expected_checkpoint_revision: registered.checkpoint_revision,
            expected_control_revision: registered.control_revision,
            checkpoint_cursor: next_event,
        })
        .unwrap();
    assert_eq!(advanced.checkpoint_cursor, next_event);
    assert_eq!(
        advanced.checkpoint_revision,
        registered.checkpoint_revision + 1
    );

    fixture
        .store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: ModelStateRevision::new(2),
            controls: LearningControls::new(false, true),
        })
        .unwrap();
    let disabled_head = journal_head(&fixture.store, project);
    assert!(matches!(
        fixture
            .store
            .advance_user_behavior_cursor(AdvanceUserBehaviorCursorInput {
                project,
                model: fixture.model,
                source: source.id(),
                expected_checkpoint_revision: advanced.checkpoint_revision,
                expected_control_revision: advanced.control_revision,
                checkpoint_cursor: next_event,
            }),
        Err(StoreError::RevisionConflict)
    ));

    fixture
        .store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: ModelStateRevision::new(3),
            controls: LearningControls::new(true, true),
        })
        .unwrap();
    let reenabled = fixture
        .store
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    assert_eq!(reenabled.enable_cursor, disabled_head);
    assert_eq!(reenabled.checkpoint_cursor, disabled_head);
    assert_eq!(reenabled.control_revision, advanced.control_revision + 2);
}

#[test]
fn retry_of_committed_answer_does_not_reactivate_removed_learning_source() {
    let fixture = fixture();
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture is project-scoped"),
    };
    let mut expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    let late_registration = register_source(
        &fixture,
        &source,
        expected_state,
        Some(fixture.answer_command),
        false,
    );
    assert!(late_registration.first_cursor.is_none());
    assert!(matches!(
        fixture
            .store
            .user_behavior_cursor(project, fixture.model, source.id()),
        Err(StoreError::UserBehaviorCursorMissing)
    ));

    register_source(&fixture, &source, expected_state, None, false);
    expected_state = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap()
        .state_revision;
    let original_cursor = fixture
        .store
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    fixture
        .store
        .remove_model_source(RemoveModelSourceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state,
            source: source.id(),
        })
        .unwrap();

    let retry = register_source(
        &fixture,
        &source,
        expected_state,
        Some(fixture.answer_command),
        true,
    );
    assert!(retry.first_cursor.is_none());
    assert!(retry.last_cursor.is_none());
    assert!(matches!(
        fixture
            .store
            .user_behavior_cursor(project, fixture.model, source.id()),
        Err(StoreError::UserBehaviorCursorMissing)
    ));

    let expected_state = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap()
        .state_revision;
    let head_before_reactivation = journal_head(&fixture.store, project);
    register_source(&fixture, &source, expected_state, None, true);
    let cursor = fixture
        .store
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    let project_head = journal_head(&fixture.store, project);
    assert_eq!(cursor.enable_cursor, head_before_reactivation);
    assert_eq!(cursor.checkpoint_cursor, head_before_reactivation);
    assert!(project_head > head_before_reactivation);
    assert!(cursor.control_revision > original_cursor.control_revision);
    assert!(matches!(
        fixture
            .store
            .advance_user_behavior_cursor(AdvanceUserBehaviorCursorInput {
                project,
                model: fixture.model,
                source: source.id(),
                expected_checkpoint_revision: original_cursor.checkpoint_revision,
                expected_control_revision: original_cursor.control_revision,
                checkpoint_cursor: cursor.checkpoint_cursor,
            }),
        Err(StoreError::RevisionConflict)
    ));
}

#[test]
fn schema_42_migration_backfills_active_source_cursor_without_history() {
    let fixture = fixture();
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture is project-scoped"),
    };
    let expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    let evidence = episode(&fixture, &source, "migration-cursor-backfill");
    fixture
        .store
        .record_evidence(RecordEvidenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            fence: None,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state,
            source: source.clone(),
            episode: evidence,
        })
        .unwrap();
    let database = fixture.database.clone();
    drop(fixture.store);
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "DROP TRIGGER IF EXISTS blocked_run_resumes_reject_generic_attempts;
             DROP TABLE IF EXISTS blocked_run_resumes;
             ALTER TABLE seats DROP COLUMN working_directory_path;
             ALTER TABLE seats DROP COLUMN working_directory_revision;
             ALTER TABLE attempts DROP COLUMN provider_dispatch_certainty;
             DROP INDEX IF EXISTS one_prepared_patch_mutation_round_per_project; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_new_snapshot; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_hash; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_exists; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_before_bytes; ALTER TABLE project_mutation_rounds DROP COLUMN patch_member_count; ALTER TABLE project_mutation_rounds DROP COLUMN patch_state;
             DROP TABLE user_behavior_cursors;
             ALTER TABLE wake_intents DROP COLUMN continuation_context;",
        )
        .unwrap();
    connection.pragma_update(None, "user_version", 42).unwrap();
    drop(connection);

    let migrated = Store::open(&database).unwrap();
    let cursor = migrated
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    let project_head = migrated
        .events_after(project, EventCursor::new(0), 100)
        .unwrap()
        .next_cursor;
    assert_eq!(cursor.enable_cursor, project_head);
    assert_eq!(cursor.checkpoint_cursor, project_head);
    assert_eq!(cursor.checkpoint_revision, 0);
    assert_eq!(cursor.control_revision, 1);
}

#[test]
fn schema_43_migration_preserves_populated_behavior_cursor_and_unknown_dispatch() {
    let fixture = fixture();
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture is project-scoped"),
    };
    let expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    register_source(&fixture, &source, expected_state, None, false);
    let cursor_before = fixture
        .store
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    assert_eq!(cursor_before.checkpoint_cursor, cursor_before.enable_cursor);
    assert!(cursor_before.enable_cursor.get() > 0);
    let (run, attempt) = completed_generation(&fixture);
    let database = fixture.database.clone();
    drop(fixture.operations.into_inner());
    drop(fixture.store);

    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "DROP INDEX IF EXISTS one_prepared_patch_mutation_round_per_project; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_new_snapshot; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_hash; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_exists; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_before_bytes; ALTER TABLE project_mutation_rounds DROP COLUMN patch_member_count; ALTER TABLE project_mutation_rounds DROP COLUMN patch_state;
             DROP TRIGGER blocked_run_resumes_reject_generic_attempts;
             DROP TABLE blocked_run_resumes;
             ALTER TABLE seats DROP COLUMN working_directory_path;
             ALTER TABLE seats DROP COLUMN working_directory_revision;
             ALTER TABLE attempts DROP COLUMN provider_dispatch_certainty;
             ALTER TABLE wake_intents DROP COLUMN continuation_context;
             PRAGMA user_version=43;",
        )
        .unwrap();
    drop(connection);

    let migrated = Store::open(&database).unwrap();
    let cursor_after = migrated
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    drop(migrated);

    let connection = rusqlite::Connection::open(&database).unwrap();
    let certainty_is_unknown: bool = connection
        .query_row(
            "SELECT provider_dispatch_certainty IS NULL FROM attempts
             WHERE run_id=?1 AND attempt_id=?2",
            rusqlite::params![run.to_string(), attempt.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();

    assert_eq!(cursor_after, cursor_before);
    assert!(certainty_is_unknown);
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}

fn record(
    fixture: &Fixture,
    expected_state: ModelStateRevision,
    source: ModelSource,
    episode: EvidenceEpisode,
    command_id: CommandId,
) -> hull_store::CommitReceipt {
    fixture
        .store
        .record_evidence(RecordEvidenceInput {
            command_id,
            actor: Actor::User,
            fence: None,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state,
            source,
            episode,
        })
        .unwrap()
}

#[allow(
    clippy::too_many_lines,
    reason = "One fixture helper constructs a completed generation with its persisted attempt and evidence."
)]
fn completed_generation(fixture: &Fixture) -> (RunId, AttemptId) {
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture uses a project scope"),
    };
    let seat = SeatId::new();
    fixture
        .store
        .create_seat(CommandId::new(), project, seat, "M1 generator", "worker")
        .unwrap();
    let task = hull_core::TaskId::new();
    fixture
        .store
        .create_task(
            CommandId::new(),
            project,
            task,
            "M1 model generation",
            hull_core::QueueItemId::new(),
            seat,
        )
        .unwrap();
    let fence = super::test_acquire_owner(
        &fixture.store,
        project,
        seat,
        "m1-store-test",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap()
    .fence;
    let run = RunId::new();
    let operation = fixture.store.begin_project_operation(project).unwrap();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("generation/instructions.md").unwrap(),
        ContentHash::sha256(b"generation instructions"),
    );
    fixture
        .store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source_revision.clone()],
            ),
            &operation.as_ref(),
        )
        .unwrap();
    let attempt = AttemptId::new();
    fixture
        .store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".to_owned(),
                route: "m1-test".to_owned(),
                model: "fixture-model".to_owned(),
                source_revision,
                credential_ref: None,
            },
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    fixture
        .store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    fixture
        .store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    fixture.operations.borrow_mut().push(operation);
    (run, attempt)
}

fn revision(
    fixture: &Fixture,
    evidence: EvidenceEpisodeId,
    evidence_cursor: u64,
    generation: (RunId, AttemptId),
    revision_number: u64,
    previous: Option<UserModelRevisionId>,
    expected_state: ModelStateRevision,
) -> UserModelRevision {
    let dimensions = [
        ModelDimension::Priorities,
        ModelDimension::Tradeoffs,
        ModelDimension::Risk,
        ModelDimension::Taste,
        ModelDimension::Communication,
    ];
    let beliefs = dimensions
        .into_iter()
        .map(|dimension| {
            ConditionalBelief::new(ConditionalBeliefInput {
                dimension,
                condition: "when choices are comparable".to_owned(),
                belief: "prefers a clear tradeoff".to_owned(),
                supporting: vec![evidence],
                counterexamples: Vec::new(),
                uncertainty: BeliefUncertainty::Supported,
            })
            .unwrap()
        })
        .collect();
    UserModelRevision::new(UserModelRevisionInput {
        model: fixture.model,
        id: UserModelRevisionId::new(),
        revision: ModelRevision::new(revision_number).unwrap(),
        previous,
        scope: fixture.scope.clone(),
        expected_state,
        evidence_cursor: EvidenceCursor::new(evidence_cursor),
        policy_revision: 1,
        beliefs,
        insufficient_dimensions: Vec::new(),
        generation_run: generation.0,
        generation_attempt: generation.1,
        schema_version: 1,
        counting_revision: 1,
        committed_at: Timestamp::now(),
    })
    .unwrap()
}

fn seat_episode(
    fixture: &Fixture,
    source: &ModelSource,
    actor: Actor,
    origin_event: hull_core::EventId,
) -> EvidenceEpisode {
    EvidenceEpisode::new(EvidenceEpisodeInput {
        id: EvidenceEpisodeId::new(),
        source: source.id(),
        source_revision: source.revision().clone(),
        origin_event: Some(origin_event),
        dedup_key: "seat-evidence".to_owned(),
        scope: fixture.scope.clone(),
        actor,
        trust: EvidenceTrust::AgentInference,
        situation: "A worker observed a repeated preference".to_owned(),
        options: vec!["A".to_owned(), "B".to_owned()],
        selection_or_correction: "A".to_owned(),
        rationale: None,
        supersedes: None,
        occurred_at: None,
        recorded_at: Timestamp::now(),
    })
    .unwrap()
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One public workflow verifies bootstrap, durable record, exact replay, and reopen deduplication."
)]
fn public_store_bootstraps_records_replays_and_deduplicates_atomically_across_reopen() {
    let mut fixture = fixture();
    let initial = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(initial.state_revision, ModelStateRevision::new(0));
    assert_eq!(initial.evidence_cursor, hull_core::EvidenceCursor::new(0));
    assert!(!initial.controls.learn_enabled());
    assert!(initial.event_cursor.get() > 0);

    let expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    let first_episode = episode(&fixture, &source, "choice-1");
    let command_id = CommandId::new();
    let first_receipt = record(
        &fixture,
        expected_state,
        source.clone(),
        first_episode.clone(),
        command_id,
    );
    assert!(first_receipt.first_cursor.is_some());
    let after_record = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(after_record.state_revision, ModelStateRevision::new(2));
    assert_eq!(after_record.evidence_cursor.get(), 1);
    assert_eq!(after_record.source_set_revision, 1);
    assert_eq!(after_record.last_actor, Some(Actor::User));

    let replay = record(
        &fixture,
        expected_state,
        source.clone(),
        first_episode.clone(),
        command_id,
    );
    assert_eq!(replay, first_receipt);
    let changed_payload = fixture.store.record_evidence(RecordEvidenceInput {
        command_id,
        actor: Actor::System,
        fence: None,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state,
        source: source.clone(),
        episode: first_episode.clone(),
    });
    assert!(matches!(
        changed_payload,
        Err(StoreError::CommandPayloadConflict)
    ));

    let duplicate = record(
        &fixture,
        after_record.state_revision,
        source.clone(),
        first_episode.clone(),
        CommandId::new(),
    );
    assert!(duplicate.first_cursor.is_none());
    let after_dedup = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(after_dedup.state_revision, after_record.state_revision);
    assert_eq!(after_dedup.evidence_cursor, after_record.evidence_cursor);
    assert_eq!(after_dedup.event_cursor, after_record.event_cursor);

    let second_episode = episode(&fixture, &source, "choice-2");
    record(
        &fixture,
        after_record.state_revision,
        source,
        second_episode,
        CommandId::new(),
    );
    let after_existing_source_evidence = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(
        after_existing_source_evidence.state_revision,
        after_record.state_revision
    );
    assert_eq!(after_existing_source_evidence.evidence_cursor.get(), 2);
    assert_eq!(after_existing_source_evidence.source_set_revision, 1);
    assert!(after_existing_source_evidence.event_cursor > after_record.event_cursor);

    drop(fixture.store);
    let connection = rusqlite::Connection::open(&fixture.database).unwrap();
    let schema_version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    let event_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
        .unwrap();
    assert_eq!(schema_version, CURRENT_SCHEMA_VERSION);
    assert!(event_count >= 3);
    drop(connection);
    fixture.store = Store::open(&fixture.database).unwrap();
    let reopened = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(reopened, after_existing_source_evidence);
    assert!(fixture.directory.path().exists());
}

#[test]
fn source_pages_keep_pinned_registration_members_after_removal_and_reject_foreign_cursor() {
    let fixture = fixture();
    let mut expected_state = enable_learning(&fixture);
    let mut sources = Vec::new();
    for index in 0..3 {
        let source = source(&fixture, ModelSourceId::new());
        let episode = episode(&fixture, &source, &format!("choice-{index}"));
        record(
            &fixture,
            expected_state,
            source.clone(),
            episode,
            CommandId::new(),
        );
        expected_state = fixture
            .store
            .user_model_snapshot(fixture.model, fixture.scope.clone())
            .unwrap()
            .state_revision;
        sources.push(source.id());
    }
    let first = fixture
        .store
        .model_sources_page(fixture.model, fixture.scope.clone(), None, 1)
        .unwrap();
    let cursor = first
        .next
        .clone()
        .expect("three registered sources paginate");
    let remaining = fixture
        .store
        .model_sources_page(
            fixture.model,
            fixture.scope.clone(),
            Some(cursor.clone()),
            100,
        )
        .unwrap();
    let removed_id = remaining.sources.last().unwrap().id();
    fixture
        .store
        .remove_model_source(RemoveModelSourceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state,
            source: removed_id,
        })
        .unwrap();
    let after_removal = fixture
        .store
        .model_sources_page(fixture.model, fixture.scope.clone(), Some(cursor), 100)
        .unwrap();
    assert_eq!(after_removal.source_set_revision, 3);
    assert!(
        after_removal.sources.iter().any(|source| {
            source.id() == removed_id && source.status() == SourceStatus::Removed
        })
    );

    let wrong_scope =
        fixture
            .store
            .model_sources_page(fixture.model, ModelScope::OwnerGlobal, first.next, 1);
    assert!(matches!(
        wrong_scope,
        Err(StoreError::InvalidUserModelCursor)
    ));
    assert_eq!(sources.len(), 3);
}

#[test]
fn evidence_pages_enforce_complete_response_byte_limit_and_query_bound_cursors() {
    let fixture = fixture();
    let expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    let episode = episode(&fixture, &source, "bounded-page");
    record(&fixture, expected_state, source, episode, CommandId::new());
    assert!(matches!(
        fixture
            .store
            .evidence_page(fixture.model, fixture.scope.clone(), None, 1, 1),
        Err(StoreError::LimitExceeded)
    ));
    let page = fixture
        .store
        .evidence_page(fixture.model, fixture.scope.clone(), None, 1, 1024 * 1024)
        .unwrap();
    assert_eq!(page.episodes.len(), 1);
    let foreign_cursor = hull_store::EvidencePageCursor {
        model: fixture.model,
        scope: ModelScope::OwnerGlobal,
        high_water: page.high_water,
        after: Some(page.high_water),
    };
    assert!(matches!(
        fixture.store.evidence_page(
            fixture.model,
            fixture.scope.clone(),
            Some(foreign_cursor),
            1,
            1024 * 1024,
        ),
        Err(StoreError::InvalidUserModelCursor)
    ));
}

#[test]
fn non_bootstrap_mutations_report_missing_model_without_persisting_default_state() {
    let fixture = fixture();
    let expected_state = ModelStateRevision::new(1);

    let controls = fixture
        .store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state,
            controls: LearningControls::new(true, true),
        });
    assert!(matches!(controls, Err(StoreError::UserModelNotFound)));

    let removal = fixture.store.remove_model_source(RemoveModelSourceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state,
        source: ModelSourceId::new(),
    });
    assert!(matches!(removal, Err(StoreError::UserModelNotFound)));

    let source = source(&fixture, ModelSourceId::new());
    let episode = episode(&fixture, &source, "missing-model");
    let recording = fixture.store.record_evidence(RecordEvidenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        fence: None,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state,
        source,
        episode,
    });
    assert!(matches!(recording, Err(StoreError::UserModelNotFound)));

    let connection = rusqlite::Connection::open(&fixture.database).unwrap();
    let aggregate_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM user_model_aggregates WHERE model_id=?1",
            [fixture.model.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(aggregate_count, 0);
}

#[test]
fn replacement_requires_completed_generation_and_exact_previous_revision_lineage() {
    let fixture = fixture();
    let expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    let evidence = episode(&fixture, &source, "model-revision-evidence");
    record(
        &fixture,
        expected_state,
        source,
        evidence.clone(),
        CommandId::new(),
    );
    let state_after_evidence = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap()
        .state_revision;
    let generation = completed_generation(&fixture);
    let first = revision(
        &fixture,
        evidence.id(),
        1,
        generation,
        1,
        None,
        state_after_evidence,
    );
    let first_id = first.id();
    fixture
        .store
        .replace_user_model(ReplaceUserModelInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            fence: None,
            revision: first,
        })
        .unwrap();
    let active = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(
        active.active_revision.as_ref().map(UserModelRevision::id),
        Some(first_id)
    );

    let wrong_lineage = revision(
        &fixture,
        evidence.id(),
        1,
        generation,
        2,
        None,
        active.state_revision,
    );
    assert!(matches!(
        fixture.store.replace_user_model(ReplaceUserModelInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            fence: None,
            revision: wrong_lineage,
        }),
        Err(StoreError::RevisionConflict)
    ));
    let after_conflict = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(after_conflict, active);

    let next = revision(
        &fixture,
        evidence.id(),
        1,
        generation,
        2,
        Some(first_id),
        active.state_revision,
    );
    fixture
        .store
        .replace_user_model(ReplaceUserModelInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            fence: None,
            revision: next,
        })
        .unwrap();
    let replaced = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(
        replaced.active_revision.as_ref().unwrap().revision().get(),
        2
    );
}

#[test]
fn replacement_is_rejected_when_learning_was_disabled_after_generation_admission() {
    let fixture = fixture();
    let expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    let evidence = episode(&fixture, &source, "disabled-learning-evidence");
    record(
        &fixture,
        expected_state,
        source,
        evidence.clone(),
        CommandId::new(),
    );
    let before_disable = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    let generation = completed_generation(&fixture);
    fixture
        .store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: before_disable.state_revision,
            controls: LearningControls::new(false, true),
        })
        .unwrap();
    let after_disable = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    let late_candidate = revision(
        &fixture,
        evidence.id(),
        after_disable.evidence_cursor.get(),
        generation,
        1,
        None,
        after_disable.state_revision,
    );
    assert!(matches!(
        fixture.store.replace_user_model(ReplaceUserModelInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            fence: None,
            revision: late_candidate,
        }),
        Err(StoreError::RevisionConflict)
    ));
    let unchanged = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(unchanged, after_disable);
    assert!(unchanged.active_revision.is_none());
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One restart-safe workflow proves forgetting a source purges dependent content before rebuild."
)]
fn forgetting_a_source_purges_dependent_content_before_restart_safe_rebuild() {
    let (_directory, database, model, scope, forgotten_source, forgotten_episode, replacement_id) = {
        let fixture = fixture();
        let expected_state = enable_learning(&fixture);
        let first_source = source(&fixture, ModelSourceId::new());
        let first_evidence = episode(&fixture, &first_source, "lineage-first-evidence");
        record(
            &fixture,
            expected_state,
            first_source.clone(),
            first_evidence.clone(),
            CommandId::new(),
        );
        let state_after_evidence = fixture
            .store
            .user_model_snapshot(fixture.model, fixture.scope.clone())
            .unwrap()
            .state_revision;
        let first = revision(
            &fixture,
            first_evidence.id(),
            1,
            completed_generation(&fixture),
            1,
            None,
            state_after_evidence,
        );
        fixture
            .store
            .replace_user_model(ReplaceUserModelInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                fence: None,
                revision: first,
            })
            .unwrap();

        let before_removal = fixture
            .store
            .user_model_snapshot(fixture.model, fixture.scope.clone())
            .unwrap();
        fixture
            .store
            .remove_model_source(RemoveModelSourceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                model: fixture.model,
                scope: fixture.scope.clone(),
                expected_state: before_removal.state_revision,
                source: first_source.id(),
            })
            .unwrap();
        let after_removal = fixture
            .store
            .user_model_snapshot(fixture.model, fixture.scope.clone())
            .unwrap();
        assert!(after_removal.active_revision.is_none());
        let forgotten_page = fixture
            .store
            .evidence_page(fixture.model, fixture.scope.clone(), None, 10, 16 * 1024)
            .unwrap();
        assert_eq!(forgotten_page.episodes, []);

        let replacement_source = source(&fixture, ModelSourceId::new());
        let replacement_evidence = episode(&fixture, &replacement_source, "lineage-next-evidence");
        record(
            &fixture,
            after_removal.state_revision,
            replacement_source,
            replacement_evidence.clone(),
            CommandId::new(),
        );
        let before_replacement = fixture
            .store
            .user_model_snapshot(fixture.model, fixture.scope.clone())
            .unwrap();
        let replacement = revision(
            &fixture,
            replacement_evidence.id(),
            before_replacement.evidence_cursor.get(),
            completed_generation(&fixture),
            1,
            None,
            before_replacement.state_revision,
        );
        let replacement_id = replacement.id();
        fixture
            .store
            .replace_user_model(ReplaceUserModelInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                fence: None,
                revision: replacement,
            })
            .unwrap();

        (
            fixture.directory,
            fixture.database,
            fixture.model,
            fixture.scope,
            first_source.id(),
            first_evidence.id(),
            replacement_id,
        )
    };
    let reopened_store = Store::open(database).unwrap();
    let reopened = reopened_store
        .user_model_snapshot(model, scope.clone())
        .unwrap();
    let active = reopened
        .active_revision
        .expect("replacement is active after reopen");
    assert_eq!(active.id(), replacement_id);
    assert_eq!(active.previous(), None);
    assert_eq!(active.revision().get(), 1);
    let reopened_page = reopened_store
        .evidence_page(model, scope.clone(), None, 10, 16 * 1024)
        .unwrap();
    assert_eq!(reopened_page.episodes.len(), 1);
    assert_ne!(reopened_page.episodes[0].id(), forgotten_episode);
    let source_page = reopened_store
        .model_sources_page(model, scope, None, 10)
        .unwrap();
    let forgotten_source = source_page
        .sources
        .iter()
        .find(|source| source.id() == forgotten_source)
        .expect("forgetting retains a non-content source tombstone");
    assert_eq!(forgotten_source.status(), SourceStatus::Removed);
}

#[test]
fn evidence_actor_fences_are_required_for_seats_and_forbidden_for_users() {
    let fixture = fixture();
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture uses a project scope"),
    };
    let seat = SeatId::new();
    fixture
        .store
        .create_seat(CommandId::new(), project, seat, "M1 seat", "worker")
        .unwrap();
    let fence = super::test_acquire_owner(
        &fixture.store,
        project,
        seat,
        "m1-fence-test",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap()
    .fence;
    let expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    let seat_event_episode =
        seat_episode(&fixture, &source, Actor::Seat(seat), fixture.origin_event);

    let missing_fence = fixture.store.record_evidence(RecordEvidenceInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(seat),
        fence: None,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state,
        source: source.clone(),
        episode: seat_event_episode.clone(),
    });
    assert!(matches!(
        missing_fence,
        Err(StoreError::UserModelNotAuthorized)
    ));

    let user_with_fence = fixture.store.record_evidence(RecordEvidenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        fence: Some(fence),
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state,
        source: source.clone(),
        episode: episode(&fixture, &source, "user-spurious-fence"),
    });
    assert!(matches!(
        user_with_fence,
        Err(StoreError::UserModelNotAuthorized)
    ));

    let connection = rusqlite::Connection::open(&fixture.database).unwrap();
    connection
        .execute(
            "UPDATE owner_leases SET generation=generation+1 WHERE seat_id=?1",
            [seat.to_string()],
        )
        .unwrap();
    drop(connection);
    let stale_fence = fixture.store.record_evidence(RecordEvidenceInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(seat),
        fence: Some(fence),
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state,
        source,
        episode: seat_event_episode,
    });
    assert!(matches!(stale_fence, Err(StoreError::StaleFence)));
    let unchanged = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(unchanged.evidence_cursor, EvidenceCursor::new(0));
    assert_eq!(unchanged.state_revision, expected_state);
}

#[test]
fn controls_replay_precedes_cas_and_noop_changes_do_not_advance_state_or_events() {
    let fixture = fixture();
    let enable = SetLearningControlsInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state: ModelStateRevision::new(0),
        controls: LearningControls::new(true, true),
    };
    let enabled = fixture.store.set_learning_controls(enable.clone()).unwrap();
    assert_eq!(
        fixture.store.set_learning_controls(enable.clone()).unwrap(),
        enabled
    );
    assert!(enabled.first_cursor.is_some());

    let no_op = SetLearningControlsInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state: ModelStateRevision::new(1),
        controls: LearningControls::new(true, true),
    };
    let no_op_receipt = fixture.store.set_learning_controls(no_op.clone()).unwrap();
    assert!(no_op_receipt.first_cursor.is_none());
    let after_no_op = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(after_no_op.state_revision, ModelStateRevision::new(1));
    assert_eq!(after_no_op.event_cursor, enabled.last_cursor.unwrap());

    let disable = SetLearningControlsInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state: ModelStateRevision::new(1),
        controls: LearningControls::default(),
    };
    let disabled = fixture.store.set_learning_controls(disable).unwrap();
    assert!(disabled.first_cursor.is_some());

    // Exact replay remains valid after state has advanced beyond its original CAS token.
    assert_eq!(
        fixture.store.set_learning_controls(no_op.clone()).unwrap(),
        no_op_receipt
    );
    let mut changed_replay = no_op;
    changed_replay.controls = LearningControls::default();
    assert!(matches!(
        fixture.store.set_learning_controls(changed_replay),
        Err(StoreError::CommandPayloadConflict)
    ));

    let before_rejections = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    let stale = fixture
        .store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: ModelStateRevision::new(1),
            controls: LearningControls::new(true, false),
        });
    assert!(matches!(stale, Err(StoreError::RevisionConflict)));
    let non_user = fixture
        .store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::System,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: before_rejections.state_revision,
            controls: LearningControls::new(true, false),
        });
    assert!(matches!(non_user, Err(StoreError::UserModelNotAuthorized)));
    let after_rejections = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(after_rejections, before_rejections);
}

#[test]
fn project_creation_event_cannot_authorize_user_choice_evidence() {
    let fixture = fixture();
    let expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    let evidence = episode_from_origin(
        &fixture,
        &source,
        "not-a-choice-event",
        fixture.non_choice_event,
    );
    let result = fixture.store.record_evidence(RecordEvidenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        fence: None,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state,
        source,
        episode: evidence,
    });
    assert!(matches!(result, Err(StoreError::UserModelNotAuthorized)));
    let snapshot = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope)
        .unwrap();
    assert_eq!(snapshot.evidence_cursor, EvidenceCursor::new(0));
    assert_eq!(snapshot.state_revision, expected_state);
}

#[test]
fn user_choice_evidence_must_match_the_authoritative_answer_value() {
    let fixture = fixture();
    let expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    let evidence = episode_with_selection(
        &fixture,
        &source,
        "mismatched-choice",
        fixture.origin_event,
        "Option B",
    );
    let result = fixture.store.record_evidence(RecordEvidenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        fence: None,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state,
        source,
        episode: evidence,
    });
    assert!(matches!(result, Err(StoreError::UserModelNotAuthorized)));
    let snapshot = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope)
        .unwrap();
    assert_eq!(snapshot.evidence_cursor, EvidenceCursor::new(0));
}

#[test]
fn owner_global_model_bootstrap_uses_global_journal_without_project_scope() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("owner-global.sqlite3")).unwrap();
    store
        .create_project(CommandId::new(), ProjectId::new(), "Cursor high-water")
        .unwrap();
    let model = UserModelId::new();
    let scope = ModelScope::OwnerGlobal;
    let before = store.user_model_snapshot(model, scope.clone()).unwrap();
    assert_eq!(before.scope, scope);
    assert_eq!(before.state_revision, ModelStateRevision::new(0));
    assert!(!before.controls.learn_enabled());
    assert!(before.event_cursor.get() > 0);

    let receipt = store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model,
            scope: scope.clone(),
            expected_state: ModelStateRevision::new(0),
            controls: LearningControls::new(true, false),
        })
        .unwrap();
    assert!(receipt.first_cursor.is_some());
    let after = store.user_model_snapshot(model, scope).unwrap();
    assert_eq!(after.state_revision, ModelStateRevision::new(1));
    assert!(after.controls.learn_enabled());
    assert!(!after.controls.use_enabled());
    assert!(after.event_cursor > before.event_cursor);
}

#[test]
fn schema_seventeen_migrates_user_model_tables_without_changing_journal_high_water() {
    let mut fixture = fixture();
    drop(fixture.store);
    let connection = rusqlite::Connection::open(&fixture.database).unwrap();
    let event_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
        .unwrap();
    let event_sequence: i64 = connection
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name='events'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    connection
        .execute_batch(
            "PRAGMA foreign_keys=OFF;
         DROP TABLE seat_turn_limits;
         DROP TABLE user_model_revisions;
         DROP TABLE user_model_episodes;
         DROP TABLE user_behavior_cursors;
         DROP TABLE user_model_sources;
         DROP TABLE user_model_aggregates;
         DROP TABLE routine_occurrences;
         DROP TABLE routine_revisions;
         DROP TABLE routines;
         DROP TABLE seat_todo_plans;
         DROP TABLE work_execution_inputs;
         DROP TABLE context_compaction_checkpoints;
         DROP INDEX seats_by_project_pod;
         ALTER TABLE seats DROP COLUMN pod_id;
         DROP INDEX pods_by_project_created;
         DROP TABLE pods;
         DROP INDEX projects_by_archive_order;
         ALTER TABLE projects DROP COLUMN archived_at;
         ALTER TABLE projects DROP COLUMN sort_order;
         ALTER TABLE projects DROP COLUMN root;
         ALTER TABLE queue_items DROP COLUMN handoff_context_json;",
        )
        .unwrap();
    connection
        .execute_batch(
            "DROP INDEX IF EXISTS one_prepared_patch_mutation_round_per_project; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_new_snapshot; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_hash; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_exists; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_before_bytes; ALTER TABLE project_mutation_rounds DROP COLUMN patch_member_count; ALTER TABLE project_mutation_rounds DROP COLUMN patch_state;
             DROP TRIGGER IF EXISTS blocked_run_resumes_reject_generic_attempts;
             DROP TABLE IF EXISTS blocked_run_resumes;
             ALTER TABLE seats DROP COLUMN working_directory_path;
             ALTER TABLE seats DROP COLUMN working_directory_revision;
             ALTER TABLE attempts DROP COLUMN provider_dispatch_certainty;
             DROP TABLE work_outcomes; ALTER TABLE work_acceptances DROP COLUMN outcome_revision; DROP INDEX manual_compact_caller_requests_by_seat; DROP TABLE manual_compact_caller_requests; DROP TABLE host_conversation_draft; DROP TABLE host_conversation_turns; DROP TABLE routine_send_command_reservations; DROP TABLE routine_send_operations; ALTER TABLE wake_intents DROP COLUMN continuation_context;",
        )
        .unwrap();
    connection.pragma_update(None, "user_version", 17).unwrap();
    drop(connection);

    fixture.store = Store::open(&fixture.database).unwrap();
    let connection = rusqlite::Connection::open(&fixture.database).unwrap();
    let migrated_version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    let migrated_event_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
        .unwrap();
    let migrated_event_sequence: i64 = connection
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name='events'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let has_undo_unavailable_marker: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('staged_writes')
                           WHERE name='undo_unavailable_round_id')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let has_seat_model_revision: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('seats')
                           WHERE name='model_route_revision')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(migrated_version, CURRENT_SCHEMA_VERSION);
    assert_eq!(migrated_event_count, event_count);
    assert_eq!(migrated_event_sequence, event_sequence);
    assert!(has_undo_unavailable_marker);
    assert!(has_seat_model_revision);
}

#[test]
fn schema_v37_with_seat_model_columns_gains_missing_undo_marker_before_v38() {
    let mut fixture = fixture();
    drop(fixture.store);
    let connection = rusqlite::Connection::open(&fixture.database).unwrap();
    connection
        .execute_batch(
            "DROP TRIGGER IF EXISTS blocked_run_resumes_reject_generic_attempts;
             DROP TABLE IF EXISTS blocked_run_resumes;
             ALTER TABLE seats DROP COLUMN working_directory_path;
             ALTER TABLE seats DROP COLUMN working_directory_revision;
             ALTER TABLE attempts DROP COLUMN provider_dispatch_certainty;
             ALTER TABLE staged_writes DROP COLUMN undo_unavailable_round_id;
             DROP TABLE work_outcomes; ALTER TABLE work_acceptances DROP COLUMN outcome_revision;
             DROP TABLE host_conversation_draft;
             DROP TABLE host_conversation_turns;
             DROP INDEX manual_compact_caller_requests_by_seat;
             DROP TABLE manual_compact_caller_requests;
             DROP TABLE routine_send_command_reservations;
             DROP TABLE routine_send_operations;
             DROP INDEX IF EXISTS one_prepared_patch_mutation_round_per_project; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_new_snapshot; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_hash; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_exists; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_before_bytes; ALTER TABLE project_mutation_rounds DROP COLUMN patch_member_count; ALTER TABLE project_mutation_rounds DROP COLUMN patch_state;
             DROP TABLE user_behavior_cursors;
             ALTER TABLE wake_intents DROP COLUMN continuation_context;
             PRAGMA user_version=37;",
        )
        .unwrap();
    drop(connection);

    fixture.store = Store::open(&fixture.database).unwrap();
    let connection = rusqlite::Connection::open(&fixture.database).unwrap();
    let migrated_version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    let has_undo_marker: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('staged_writes')
                           WHERE name='undo_unavailable_round_id')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let has_seat_model_revision: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('seats')
                           WHERE name='model_route_revision')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(migrated_version, CURRENT_SCHEMA_VERSION);
    assert!(has_undo_marker);
    assert!(has_seat_model_revision);
}
