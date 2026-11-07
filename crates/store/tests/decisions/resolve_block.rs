use super::*;

#[test]
fn resolve_block_pins_blocker_and_admits_exactly_one_wake_atomically() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            Some("Needs a decision".to_owned()),
        )
        .unwrap();

    let mut request = request(project, requester, task, item);
    request.question_kind = DecisionQuestionKind::ResolveBlock;
    request.blocked = BlockedWorkContext {
        count: 1,
        items: vec![BlockedWorkItem {
            task: Some(task),
            obligation: Some(item),
            scope: request.scope,
            summary: "Resolve the blocked obligation".to_owned(),
        }],
        summary: "One blocked obligation".to_owned(),
    };
    request.response_options[0].response = DecisionResponseKind::ResolveBlock;
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            owner: fence.seat,
            request,
        })
        .unwrap();
    let record = store
        .get_decision(Actor::Seat(requester), &[project], project, decision)
        .unwrap();
    let pin = record.snapshot.blocker_pin.unwrap();
    assert_eq!(pin.task, task);
    assert_eq!(pin.item, item);
    assert_eq!(pin.queue_version, 2);
    assert_eq!(pin.owner, requester);
    assert_eq!(pin.control_revision, None);

    let wake = WakeId::new();
    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            expected_revision: DecisionRevision::FIRST,
            command: CommandId::new(),
            actor: Actor::Seat(requester),
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::ResolveBlock {
                answer: "Proceed with the reviewed remediation".to_owned(),
            },
            proposal: None,
            note: None,
        },
        owner: Some(fence.seat),
        continuation_wake: Some(wake),
    };
    let receipt = store.answer_decision(answer.clone()).unwrap();
    assert_eq!(store.answer_decision(answer).unwrap(), receipt);
    let wakes = store.pending_wakes(project).unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].id, wake);
    assert_eq!(wakes[0].task, task);
    assert_eq!(wakes[0].target, requester);
    let answer_context = wakes[0].continuation_context.as_deref().unwrap();
    assert!(answer_context.contains("Which option should we use?"));
    assert!(answer_context.contains("Proceed with the reviewed remediation"));
    let work = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(work.obligations[0].blocked_reason, None);
    assert_eq!(work.obligations[0].queue_version, 3);
}

#[test]
fn resolve_block_rejects_changed_blocker_without_answer_event_or_wake() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            Some("Needs a decision".to_owned()),
        )
        .unwrap();
    let mut request = request(project, requester, task, item);
    request.question_kind = DecisionQuestionKind::ResolveBlock;
    request.blocked = BlockedWorkContext {
        count: 1,
        items: vec![BlockedWorkItem {
            task: Some(task),
            obligation: Some(item),
            scope: request.scope,
            summary: "Resolve the blocked obligation".to_owned(),
        }],
        summary: "One blocked obligation".to_owned(),
    };
    request.response_options[0].response = DecisionResponseKind::ResolveBlock;
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            owner: fence.seat,
            request,
        })
        .unwrap();
    store
        .set_obligation_blocked(CommandId::new(), task, item, 2, fence, None)
        .unwrap();
    let before = store
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap();
    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            expected_revision: DecisionRevision::FIRST,
            command: CommandId::new(),
            actor: Actor::Seat(requester),
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::ResolveBlock {
                answer: "Proceed with the reviewed remediation".to_owned(),
            },
            proposal: None,
            note: None,
        },
        owner: Some(fence.seat),
        continuation_wake: Some(WakeId::new()),
    };
    assert!(matches!(
        store.answer_decision(answer),
        Err(StoreError::DecisionBlockerChanged)
    ));
    let after = store
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap();
    assert_eq!(after.events.len(), before.events.len());
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());
    assert_eq!(
        store
            .get_decision(Actor::Seat(requester), &[project], project, decision)
            .unwrap()
            .snapshot
            .request
            .state,
        DecisionState::Open
    );
}
