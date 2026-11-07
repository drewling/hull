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
