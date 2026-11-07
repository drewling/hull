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
