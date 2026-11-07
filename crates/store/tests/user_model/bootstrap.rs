use super::*;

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
    fixture.store = Store::open(&fixture.database).unwrap();
    let reopened = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(reopened, after_existing_source_evidence);
    assert!(fixture.directory.path().exists());
}

#[test]
fn non_bootstrap_mutations_require_explicit_model_bootstrap() {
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
