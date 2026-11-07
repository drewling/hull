use super::*;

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
