use super::*;
use hull_core::{BlockedWorkContext, BlockedWorkItem, DecisionHistoryPage, WakeId, WakeTarget};

fn blocked_decision(
    store: &Store,
    project: ProjectId,
    requester: SeatId,
    task: TaskId,
    item: TaskId,
    holder: Actor,
) -> (DecisionId, DecisionOptionId) {
    store
        .set_task_blocked(task, requester, Some("Needs a decision".into()))
        .unwrap();
    let mut request = request(project, requester, task, item);
    request.route[0].holder = holder;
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
    let result = (request.id, request.response_options[0].id);
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner: requester,
            request,
        })
        .unwrap();
    result
}

fn answer(
    decision: DecisionId,
    option: DecisionOptionId,
    owner: SeatId,
    wake: WakeId,
) -> AnswerDecisionInput {
    AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            command: CommandId::new(),
            actor: Actor::Seat(owner),
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::ResolveBlock {
                answer: "Proceed with the reviewed remediation".into(),
            },
            proposal: None,
            note: None,
        },
        owner: Some(owner),
        continuation_wake: Some(wake),
    }
}

fn record(store: &Store, project: ProjectId, decision: DecisionId) -> hull_store::DecisionRecord {
    store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap()
}

fn history(store: &Store, project: ProjectId, decision: DecisionId) -> DecisionHistoryPage {
    store
        .decision_history_page(&[project], false, Some(project), decision, None, 10)
        .unwrap()
}

#[test]
fn resolve_block_pins_blocker_and_admits_exactly_one_wake_atomically() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let (decision, option) = blocked_decision(
        &store,
        project,
        requester,
        task,
        item,
        Actor::Seat(requester),
    );
    let record = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap();
    let pin = record.snapshot.blocker_pin.unwrap();
    assert_eq!(pin.task, task);
    assert_eq!(pin.owner, requester);

    let wake = WakeId::new();
    store
        .answer_decision(answer(decision, option, owner, wake))
        .unwrap();
    let wakes = crate::pending_wakes(&store, project).unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].id, wake);
    assert_eq!(
        wakes[0].target,
        WakeTarget::Project {
            project,
            task,
            seat: requester
        }
    );
    let context = wakes[0].continuation_context.as_deref().unwrap();
    assert!(context.contains("Which option should we use?"));
    assert!(context.contains("Proceed with the reviewed remediation"));
    assert_eq!(
        store
            .work_snapshot(project, task, 10)
            .unwrap()
            .blocked_reason,
        None
    );
}

#[test]
fn resolve_block_rejects_changed_blocker_without_answer_event_or_wake() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let (decision, option) = blocked_decision(&store, project, requester, task, item, Actor::User);
    store.set_task_blocked(task, owner, None).unwrap();
    let before = store.work_snapshot(project, task, 10).unwrap();
    let profile_before = store.user_profile().unwrap();
    let history_before = history(&store, project, decision);
    let mut answer = answer(decision, option, owner, WakeId::new());
    answer.answer.actor = Actor::User;
    answer.owner = None;
    assert!(matches!(
        store.answer_decision(answer.clone()),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::BlockerChanged
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert_eq!(crate::pending_wakes(&store, project).unwrap(), Vec::new());
    assert_eq!(store.user_profile().unwrap(), profile_before);
    assert_eq!(history(&store, project, decision), history_before);
    assert_eq!(
        record(&store, project, decision).snapshot.request.state,
        DecisionState::Open
    );

    store
        .set_task_blocked(task, owner, Some("Needs a decision".into()))
        .unwrap();
    store.answer_decision(answer.clone()).unwrap();
    let profile_after = store.user_profile().unwrap();
    assert_eq!(
        profile_after.evidence.len(),
        profile_before.evidence.len() + 1
    );
    store.answer_decision(answer).unwrap();
    assert_eq!(store.user_profile().unwrap(), profile_after);
    assert_eq!(crate::pending_wakes(&store, project).unwrap().len(), 1);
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
    let wake = WakeId::new();
    let (decision, option) = blocked_decision(
        &store,
        project,
        requester,
        task,
        item,
        Actor::Seat(requester),
    );
    store
        .answer_decision(answer(decision, option, owner, wake))
        .unwrap();
    let (decision, option) = blocked_decision(
        &store,
        project,
        requester,
        task,
        item,
        Actor::Seat(requester),
    );
    let before = store.work_snapshot(project, task, 10).unwrap();
    assert!(
        store
            .answer_decision(answer(decision, option, owner, wake))
            .is_err()
    );
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert_eq!(crate::pending_wakes(&store, project).unwrap().len(), 1);
    let record = record(&store, project, decision);
    assert_eq!(record.snapshot.request.state, DecisionState::Open);
    assert!(record.answer.is_none());
}
