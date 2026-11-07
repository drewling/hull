use super::*;
#[test]
fn loop_stop_atomically_interrupts_run_and_replays_one_user_inbox_item() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt) = start_attempt(&store, project, owner);
    let input = loop_stop_input(project, owner, fence, run, attempt);
    let command_id = input.command_id;

    let mut mismatched_scope = input.clone();
    mismatched_scope.decision.scope = Scope::new(project, Some(MissionId::new()), None).unwrap();
    assert!(matches!(
        store.stop_run_with_decision(mismatched_scope),
        Err(StoreError::InvalidDecisionState)
    ));

    let first = store.stop_run_with_decision(input.clone()).unwrap();
    let replay = store.stop_run_with_decision(input.clone()).unwrap();
    assert_eq!(replay, first);

    let link = store
        .interrupted_run_for_decision(project, input.decision.id)
        .unwrap()
        .expect("the stop decision should resolve to its interrupted run");
    assert_eq!(link.run, run);
    assert_eq!(link.attempt, attempt);
    assert_eq!(link.reason, RunStopReason::LoopDetected);
    assert_eq!(link.command_id, command_id);
    assert_eq!(link.decision_created_cursor, first.last_cursor.unwrap());
    assert!(
        store
            .interrupted_run_for_decision(project, DecisionId::new())
            .unwrap()
            .is_none()
    );

    let snapshot = store
        .generation_retry_snapshot(project, run, attempt)
        .unwrap();
    assert_eq!(snapshot.run.unwrap().state, RunState::Interrupted);
    assert_eq!(
        snapshot.requested_attempt.unwrap().state,
        AttemptState::Interrupted
    );
    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    assert_eq!(inbox.decisions[0].request.id, input.decision.id);
    let events = store
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap()
        .events;
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                &event.event,
                hull_core::DomainEvent::RunStopRecorded {
                    run: event_run,
                    reason: RunStopReason::LoopDetected,
                    ..
                } if *event_run == run
            ))
            .count(),
        1
    );
}
