use super::*;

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
    let fence = super::super::test_acquire_owner(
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
