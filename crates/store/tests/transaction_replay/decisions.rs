use super::*;

#[test]
fn decision_retry_replays_after_a_later_stop_but_cannot_retry_that_stop() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, prior_attempt) = start_attempt(&store, project, owner);
    let stop = loop_stop_input(project, owner, fence, run, prior_attempt);
    store.stop_run_with_decision(stop.clone()).unwrap();
    let pin = store
        .interrupted_run_for_decision(project, stop.decision.id)
        .unwrap()
        .unwrap();
    let route = store
        .generation_retry_snapshot(project, run, prior_attempt)
        .unwrap()
        .latest_attempt
        .unwrap()
        .route;
    release_owner(&store, project, fence, "replay-test-owner");
    let fence = store
        .acquire_owner(
            project,
            owner,
            "decision-retry",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap()
        .fence;
    let command = CommandId::new();
    let attempt = AttemptId::new();
    let payload = GeneratePayloadHashV1(ContentHash::sha256(b"explicit decision retry"));
    let receipt = store
        .admit_interrupted_generate_for_decision_with_dispatch_tracking(
            command, &payload, &pin, attempt, &route, fence,
        )
        .unwrap();
    let next_stop = loop_stop_input(project, owner, fence, run, attempt);
    store.stop_run_with_decision(next_stop).unwrap();

    assert_eq!(
        store
            .admit_interrupted_generate_for_decision_with_dispatch_tracking(
                command, &payload, &pin, attempt, &route, fence,
            )
            .unwrap(),
        receipt
    );
    assert!(matches!(
        store.admit_interrupted_generate_for_decision_with_dispatch_tracking(
            CommandId::new(),
            &payload,
            &pin,
            AttemptId::new(),
            &route,
            fence,
        ),
        Err(StoreError::InvalidTransition)
    ));
    let mut wrong_pin = pin.clone();
    wrong_pin.attempt = attempt;
    assert!(matches!(
        store.replay_generate_for_decision_with_dispatch_tracking(command, &payload, &wrong_pin),
        Err(StoreError::CommandPayloadConflict)
    ));
    drop(store);
    let reopened = open_store(&directory);
    let replay = reopened
        .replay_generate_for_decision_with_dispatch_tracking(command, &payload, &pin)
        .unwrap()
        .unwrap();
    assert_eq!(replay.receipt, receipt);
    assert_eq!(replay.attempt, attempt);
    assert_eq!(replay.context.run, run);
}

#[test]
fn concurrent_decision_retries_admit_only_one_new_attempt() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, prior) = start_attempt(&store, project, owner);
    let stop = loop_stop_input(project, owner, fence, run, prior);
    store.stop_run_with_decision(stop.clone()).unwrap();
    let pin = store
        .interrupted_run_for_decision(project, stop.decision.id)
        .unwrap()
        .unwrap();
    let route = store
        .generation_retry_snapshot(project, run, prior)
        .unwrap()
        .latest_attempt
        .unwrap()
        .route;
    release_owner(&store, project, fence, "replay-test-owner");
    let fence = store
        .acquire_owner(
            project,
            owner,
            "concurrent-decision-retry",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap()
        .fence;
    let barrier = Arc::new(Barrier::new(2));
    let results = std::thread::scope(|scope| {
        let handles = (0..2)
            .map(|_| {
                let store = store.clone();
                let pin = pin.clone();
                let route = route.clone();
                let barrier = barrier.clone();
                scope.spawn(move || {
                    barrier.wait();
                    store.admit_interrupted_generate_for_decision_with_dispatch_tracking(
                        CommandId::new(),
                        &GeneratePayloadHashV1(ContentHash::sha256(b"racing retry")),
                        &pin,
                        AttemptId::new(),
                        &route,
                        fence,
                    )
                })
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(StoreError::InvalidTransition)))
            .count(),
        1
    );
}

#[test]
fn run_bound_decision_replay_checks_authority_and_binds_command_to_attempt() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, task, source_item) =
        start_attempt_with_source(&store, project, owner);
    let command_id = CommandId::new();
    let input = CreateDecisionForRunInput {
        command_id,
        run,
        attempt,
        actor: Actor::Seat(owner),
        fence,
        request: run_decision_request(project, owner, fence, task, source_item),
    };

    let first = store.create_decision_for_run(input.clone()).unwrap();
    assert_eq!(
        store.create_decision_for_run(input.clone()).unwrap(),
        first,
        "an exact replay by the still-authorized attempt returns its receipt"
    );

    let (second_run, second_attempt, second_task, second_source) =
        start_attempt_with_existing_fence(&store, project, owner, fence);
    let mut reused_call = input.clone();
    reused_call.run = second_run;
    reused_call.attempt = second_attempt;
    reused_call.request.origin.task = Some(second_task);
    reused_call.request.origin.obligation = Some(second_source);
    assert!(matches!(
        store.create_decision_for_run(reused_call),
        Err(StoreError::CommandPayloadConflict)
    ));

    release_owner(&store, project, fence, "replay-test-owner");
    store
        .acquire_owner(
            project,
            owner,
            "replacement-replay-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap();
    assert!(matches!(
        store.create_decision_for_run(input),
        Err(StoreError::StaleFence)
    ));
}

#[test]
fn cancelling_run_bound_decision_unblocks_work_with_explicit_outcome() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, task, source_item) =
        start_attempt_with_source(&store, project, owner);
    let request = run_decision_request(project, owner, fence, task, source_item);
    let decision = request.id;
    store
        .create_decision_for_run(CreateDecisionForRunInput {
            command_id: CommandId::new(),
            run,
            attempt,
            actor: Actor::Seat(owner),
            fence,
            request,
        })
        .unwrap();

    let blocked = store.work_snapshot(project, task, 10).unwrap();
    let source = blocked
        .obligations
        .iter()
        .find(|item| item.id == source_item)
        .unwrap();
    assert!(
        source
            .blocked_reason
            .as_deref()
            .is_some_and(|reason| reason.contains(&decision.to_string()))
    );

    let cancel = CancelDecisionInput {
        command_id: CommandId::new(),
        decision,
        expected_revision: hull_core::DecisionRevision::FIRST,
        actor: Actor::User,
        fence: None,
        reason: "Question withdrawn".to_owned(),
        continuation_wake: Some(WakeId::new()),
    };
    let receipt = store.cancel_decision(cancel.clone()).unwrap();
    assert_eq!(store.cancel_decision(cancel.clone()).unwrap(), receipt);

    let cancelled = store
        .get_decision(Actor::User, &[project], project, decision)
        .unwrap();
    assert_eq!(cancelled.snapshot.request.state, DecisionState::Cancelled);
    let settled = store.work_snapshot(project, task, 10).unwrap();
    let source = settled
        .obligations
        .iter()
        .find(|item| item.id == source_item)
        .unwrap();
    assert_eq!(source.blocked_reason, None);

    let wakes = store.pending_wakes(project).unwrap();
    assert_eq!(
        wakes
            .iter()
            .filter(|wake| Some(wake.id) == cancel.continuation_wake)
            .count(),
        1
    );
    let wake = wakes
        .iter()
        .find(|wake| Some(wake.id) == cancel.continuation_wake)
        .expect("cancellation should schedule one continuation");
    let context: serde_json::Value = serde_json::from_str(
        wake.continuation_context
            .as_deref()
            .expect("cancellation continuation should explain its outcome"),
    )
    .unwrap();
    assert_eq!(context["kind"], "cancelled");
    assert_eq!(context["question"], "Which option should we use?");
    assert_eq!(context["reason"], "Question withdrawn");
    assert_eq!(context["answer_supplied"], false);
    assert!(
        context["safe_next_step"]
            .as_str()
            .is_some_and(|instruction| instruction.contains("Do not infer an answer"))
    );
    assert!(receipt.first_cursor < receipt.last_cursor);
}

#[test]
fn run_bound_decision_creation_serializes_with_owner_takeover() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, task, source_item) =
        start_attempt_with_source(&store, project, owner);
    let input = CreateDecisionForRunInput {
        command_id: CommandId::new(),
        run,
        attempt,
        actor: Actor::Seat(owner),
        fence,
        request: run_decision_request(project, owner, fence, task, source_item),
    };
    let barrier = Arc::new(Barrier::new(3));

    let create_store = store.clone();
    let create_barrier = Arc::clone(&barrier);
    let create = std::thread::spawn(move || {
        create_barrier.wait();
        create_store.create_decision_for_run(input)
    });

    let takeover_store = store.clone();
    let takeover_barrier = Arc::clone(&barrier);
    let takeover = std::thread::spawn(move || {
        takeover_barrier.wait();
        takeover_store.release_owner(project, fence, "replay-test-owner")?;
        takeover_store.acquire_owner(
            project,
            owner,
            "racing-replacement-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
    });

    barrier.wait();
    let create_result = create.join().unwrap();
    let takeover_fence = takeover.join().unwrap().unwrap().fence;
    assert!(takeover_fence.generation.get() > fence.generation.get());
    assert!(matches!(create_result, Ok(_) | Err(StoreError::StaleFence)));
}

#[test]
fn run_bound_decision_rejects_an_unrelated_same_scope_work_origin() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, _, _) = start_attempt_with_source(&store, project, owner);
    let foreign_task = TaskId::new();
    let foreign_source = QueueItemId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task: foreign_task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Unrelated same-scope task".into(),
            outcome: "Complete unrelated work".into(),
            done_condition: "The unrelated task is complete".into(),
            first_obligation: foreign_source,
            owner,
            source_revision: None,
        })
        .unwrap();
    let input = CreateDecisionForRunInput {
        command_id: CommandId::new(),
        run,
        attempt,
        actor: Actor::Seat(owner),
        fence,
        request: run_decision_request(project, owner, fence, foreign_task, foreign_source),
    };

    assert!(matches!(
        store.create_decision_for_run(input),
        Err(StoreError::InvalidDecisionState)
    ));
}

#[test]
fn run_bound_decision_rejects_stale_control_after_takeover_and_handback() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, task, source_item) =
        start_attempt_with_source(&store, project, owner);
    let input = CreateDecisionForRunInput {
        command_id: CommandId::new(),
        run,
        attempt,
        actor: Actor::Seat(owner),
        fence,
        request: run_decision_request(project, owner, fence, task, source_item),
    };

    store
        .set_human_control_lease(
            CommandId::new(),
            project,
            owner,
            0,
            Some(HumanControlLease {
                project,
                seat: owner,
                generation: fence.generation,
                control_revision: 1,
                expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            }),
        )
        .unwrap();
    assert!(matches!(
        store.create_decision_for_run(input.clone()),
        Err(StoreError::RevisionConflict)
    ));

    assert!(matches!(
        store.set_human_control_lease(CommandId::new(), project, owner, 1, None),
        Err(StoreError::WorkBlocked)
    ));
}

#[test]
fn run_bound_decision_creation_serializes_with_human_control_takeover() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, task, source_item) =
        start_attempt_with_source(&store, project, owner);
    let input = CreateDecisionForRunInput {
        command_id: CommandId::new(),
        run,
        attempt,
        actor: Actor::Seat(owner),
        fence,
        request: run_decision_request(project, owner, fence, task, source_item),
    };
    let barrier = Arc::new(Barrier::new(3));

    let create_store = store.clone();
    let create_barrier = Arc::clone(&barrier);
    let create = std::thread::spawn(move || {
        create_barrier.wait();
        create_store.create_decision_for_run(input)
    });

    let takeover_store = store.clone();
    let takeover_barrier = Arc::clone(&barrier);
    let takeover = std::thread::spawn(move || {
        takeover_barrier.wait();
        takeover_store.set_human_control_lease(
            CommandId::new(),
            project,
            owner,
            0,
            Some(HumanControlLease {
                project,
                seat: owner,
                generation: fence.generation,
                control_revision: 1,
                expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            }),
        )
    });

    barrier.wait();
    let create_result = create.join().unwrap();
    takeover.join().unwrap().unwrap();
    assert!(matches!(
        create_result,
        Ok(_) | Err(StoreError::RevisionConflict)
    ));
}
