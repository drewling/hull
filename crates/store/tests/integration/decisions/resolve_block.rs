use super::*;
use hull_core::{BlockedWorkContext, BlockedWorkItem, WakeId};

#[test]
fn resolve_block_pins_blocker_and_admits_exactly_one_wake_atomically() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    store
        .set_task_blocked(
            CommandId::new(),
            task,
            owner,
            Some("Needs a decision".to_owned()),
        )
        .unwrap();

    let mut request = request(project, requester, task, item);
    request.question_kind = DecisionQuestionKind::ResolveBlock;
    request.blocked = BlockedWorkContext {
        items: vec![BlockedWorkItem {
            task: Some(task),
            scope: Scope::of_project(project),
            summary: "Resolve the blocked obligation".to_owned(),
        }],
        summary: "One blocked obligation".to_owned(),
    };
    request.response_options[0].response = DecisionResponseKind::ResolveBlock;
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request,
        })
        .unwrap();
    let record = store
        .get_decision(
            hull_store::DecisionReadScope::new(
                Actor::Seat(requester),
                &[project],
                false,
                Some(project),
            ),
            decision,
        )
        .unwrap();
    let pin = record.snapshot.blocker_pin.unwrap();
    assert_eq!(pin.task, task);
    assert_eq!(pin.owner, requester);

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
        owner: Some(owner),
        continuation_wake: Some(wake),
    };
    store.answer_decision(answer).unwrap();
    let wakes = store.pending_wakes(project).unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].id, wake);
    assert_eq!(
        wakes[0].target,
        hull_core::WakeTarget::Project {
            project,
            task,
            seat: requester,
        }
    );
    let answer_context = wakes[0].continuation_context.as_deref().unwrap();
    assert!(answer_context.contains("Which option should we use?"));
    assert!(answer_context.contains("Proceed with the reviewed remediation"));
    let work = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(work.blocked_reason, None);
}

#[test]
fn resolve_block_rejects_changed_blocker_without_answer_event_or_wake() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    store
        .set_task_blocked(
            CommandId::new(),
            task,
            owner,
            Some("Needs a decision".to_owned()),
        )
        .unwrap();
    let mut request = request(project, requester, task, item);
    request.question_kind = DecisionQuestionKind::ResolveBlock;
    request.blocked = BlockedWorkContext {
        items: vec![BlockedWorkItem {
            task: Some(task),
            scope: Scope::of_project(project),
            summary: "Resolve the blocked obligation".to_owned(),
        }],
        summary: "One blocked obligation".to_owned(),
    };
    request.response_options[0].response = DecisionResponseKind::ResolveBlock;
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            owner: Some(owner),
            user_override_reason: None,
        })
        .unwrap();
    store
        .set_task_blocked(CommandId::new(), task, owner, None)
        .unwrap();
    let before = store.work_snapshot(project, task, 10).unwrap();
    let profile_before = store.user_profile().unwrap();
    let history_before = store
        .decision_history_page(
            Actor::User,
            &[project],
            false,
            Some(project),
            decision,
            None,
            10,
        )
        .unwrap();
    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            expected_revision: DecisionRevision::new(2).unwrap(),
            command: CommandId::new(),
            actor: Actor::User,
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::ResolveBlock {
                answer: "Proceed with the reviewed remediation".to_owned(),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: Some(WakeId::new()),
    };
    assert!(matches!(
        store.answer_decision(answer.clone()),
        Err(StoreError::DecisionBlockerChanged)
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());
    assert_eq!(store.user_profile().unwrap(), profile_before);
    assert_eq!(
        store
            .decision_history_page(
                Actor::User,
                &[project],
                false,
                Some(project),
                decision,
                None,
                10
            )
            .unwrap(),
        history_before
    );
    assert_eq!(
        store
            .get_decision(
                hull_store::DecisionReadScope::new(
                    Actor::Seat(requester),
                    &[project],
                    false,
                    Some(project),
                ),
                decision,
            )
            .unwrap()
            .snapshot
            .request
            .state,
        DecisionState::Open
    );

    store
        .set_task_blocked(
            CommandId::new(),
            task,
            owner,
            Some("Needs a decision".to_owned()),
        )
        .unwrap();
    store.answer_decision(answer.clone()).unwrap();
    let profile_after = store.user_profile().unwrap();
    assert_eq!(
        profile_after.evidence.len(),
        profile_before.evidence.len() + 1
    );
    store.answer_decision(answer).unwrap();
    assert_eq!(store.user_profile().unwrap(), profile_after);
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
    assert_eq!(
        store
            .work_snapshot(project, task, 10)
            .unwrap()
            .blocked_reason,
        None
    );
}

#[test]
fn duplicate_wake_rolls_back_unblock_and_answer() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let make_answer = |wake| {
        store
            .set_task_blocked(
                CommandId::new(),
                task,
                owner,
                Some("Needs a decision".into()),
            )
            .unwrap();
        let mut request = request(project, requester, task, item);
        request.question_kind = DecisionQuestionKind::ResolveBlock;
        request.blocked = BlockedWorkContext {
            items: vec![BlockedWorkItem {
                task: Some(task),
                scope: Scope::of_project(project),
                summary: "Resolve the blocked obligation".into(),
            }],
            summary: "One blocked obligation".into(),
        };
        request.response_options[0].response = DecisionResponseKind::ResolveBlock;
        let decision = request.id;
        let option = request.response_options[0].id;
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(requester),
                owner,
                request,
            })
            .unwrap();
        AnswerDecisionInput {
            answer: DecisionAnswer {
                decision,
                expected_revision: DecisionRevision::FIRST,
                command: CommandId::new(),
                actor: Actor::Seat(requester),
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option,
                payload: DecisionResponsePayload::ResolveBlock {
                    answer: "Proceed".into(),
                },
                proposal: None,
                note: None,
            },
            owner: Some(owner),
            continuation_wake: Some(wake),
        }
    };
    let wake = WakeId::new();
    store.answer_decision(make_answer(wake)).unwrap();
    let answer = make_answer(wake);
    let decision = answer.answer.decision;
    let before = store.work_snapshot(project, task, 10).unwrap();
    assert!(store.answer_decision(answer).is_err());
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
    let record = store
        .get_decision(
            hull_store::DecisionReadScope::new(Actor::User, &[project], false, Some(project)),
            decision,
        )
        .unwrap();
    assert_eq!(record.snapshot.request.state, DecisionState::Open);
    assert!(record.answer.is_none());
}
