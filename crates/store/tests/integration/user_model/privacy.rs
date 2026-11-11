use super::*;

#[test]
#[expect(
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
fn seat_evidence_rejects_nonmembers_without_mutating_snapshot() {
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
    let expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    let origin_event = completed_attempt_event_for_seat(&fixture, seat);
    let seat_event_episode = seat_episode(&fixture, &source, Actor::Seat(seat), origin_event);

    fixture
        .store
        .record_evidence(RecordEvidenceInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(seat),
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state,
            source: source.clone(),
            episode: seat_event_episode,
        })
        .unwrap();
    let accepted_snapshot = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();

    let outsider = SeatId::new();
    let rejected = fixture.store.record_evidence(RecordEvidenceInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(outsider),
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state,
        source: source.clone(),
        episode: seat_episode(
            &fixture,
            &source,
            Actor::Seat(outsider),
            fixture.origin_event,
        ),
    });
    assert!(matches!(rejected, Err(StoreError::SeatNotFound)));
    let unchanged = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(unchanged.evidence_cursor, accepted_snapshot.evidence_cursor);
    assert_eq!(unchanged.state_revision, accepted_snapshot.state_revision);
}

#[test]
fn controls_noop_changes_do_not_advance_state_or_events() {
    let fixture = fixture();
    let enable = SetLearningControlsInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state: ModelStateRevision::new(0),
        controls: LearningControls::new(true, true),
    };
    let before_enable = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    fixture.store.set_learning_controls(enable.clone()).unwrap();
    let after_enable = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert!(after_enable.event_cursor > before_enable.event_cursor);

    let no_op = SetLearningControlsInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state: ModelStateRevision::new(1),
        controls: LearningControls::new(true, true),
    };
    fixture.store.set_learning_controls(no_op.clone()).unwrap();
    let after_no_op = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap();
    assert_eq!(after_no_op.state_revision, ModelStateRevision::new(1));
    assert_eq!(after_no_op.event_cursor, after_enable.event_cursor);

    let disable = SetLearningControlsInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        model: fixture.model,
        scope: fixture.scope.clone(),
        expected_state: ModelStateRevision::new(1),
        controls: LearningControls::default(),
    };
    fixture.store.set_learning_controls(disable).unwrap();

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
        .create_project(
            CommandId::new(),
            ProjectId::new(),
            "Cursor high-water",
            std::path::Path::new("/project"),
        )
        .unwrap();
    let model = UserModelId::new();
    let scope = ModelScope::OwnerGlobal;
    let before = store.user_model_snapshot(model, scope.clone()).unwrap();
    assert_eq!(before.scope, scope);
    assert_eq!(before.state_revision, ModelStateRevision::new(0));
    assert!(!before.controls.learn_enabled());
    assert!(before.event_cursor.get() > 0);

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
    let after = store.user_model_snapshot(model, scope).unwrap();
    assert_eq!(after.state_revision, ModelStateRevision::new(1));
    assert!(after.controls.learn_enabled());
    assert!(!after.controls.use_enabled());
    assert!(after.event_cursor > before.event_cursor);
}
