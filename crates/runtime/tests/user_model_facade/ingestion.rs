use super::*;

#[tokio::test]
async fn durable_cursor_ingests_only_answers_committed_after_source_registration() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Box::pin(ingestion_fixture(&directory)).await;
    let (_, answer_receipt) = register_source_before_manual_answer(&fixture).await;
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
    let automatic_receipt = fixture
        .runtime
        .submit(RuntimeCommand::AnswerDecision(automatic_answer))
        .await
        .unwrap();

    let expected_state = fixture
        .runtime
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .await
        .unwrap()
        .state_revision;
    let progress = ingest_fixture_page(&fixture, expected_state, None).await;
    assert_eq!(progress.recorded, 1);
    assert_eq!(progress.next_cursor, answer_receipt.last_cursor.unwrap());

    let project = fixture.manual.scope.project();
    let cursor = fixture
        .runtime
        .user_behavior_cursor(project, fixture.model, fixture.source.id())
        .await
        .unwrap();
    assert_eq!(cursor.checkpoint_cursor, progress.next_cursor);
    assert_eq!(cursor.checkpoint_revision, 1);
    let skipped_automatic = ingest_fixture_page(&fixture, progress.state_revision, None).await;
    assert_eq!(skipped_automatic.recorded, 0);
    // Recording the manual answer appends an evidence event, so this cursor may
    // advance beyond the automatic answer's receipt while skipping both events.
    assert!(skipped_automatic.next_cursor >= automatic_receipt.last_cursor.unwrap());
    let cursor = fixture
        .runtime
        .user_behavior_cursor(project, fixture.model, fixture.source.id())
        .await
        .unwrap();
    assert_eq!(cursor.checkpoint_cursor, skipped_automatic.next_cursor);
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
