use super::*;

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
fn user_behavior_cursor_and_unknown_dispatch_survive_store_reopen() {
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
    drop(fixture.store);

    let reopened = Store::open(&database).unwrap();
    let cursor_after = reopened
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    drop(reopened);

    let connection = rusqlite::Connection::open(&database).unwrap();
    let certainty_is_unknown: bool = connection
        .query_row(
            "SELECT provider_dispatch_certainty IS NULL FROM attempts
             WHERE run_id=?1 AND attempt_id=?2",
            rusqlite::params![run.to_string(), attempt.to_string()],
            |row| row.get(0),
        )
        .unwrap();

    assert_eq!(cursor_after, cursor_before);
    assert!(certainty_is_unknown);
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
