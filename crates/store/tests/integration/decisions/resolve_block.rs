use super::*;
use crate::pending_wakes;
use hull_core::{
    BlockedWorkContext, BlockedWorkItem, DecisionHistoryPage, DecisionOptionId,
    DecisionQuestionKind, DecisionResponseKind, DecisionResponsePayload, WakeId,
};
use hull_store::AnswerDecisionInput;

fn blocked_decision(
    store: &Store,
    project: ProjectId,
    requester: SeatId,
    task: TaskId,
) -> (DecisionId, DecisionOptionId) {
    store
        .set_task_blocked(task, requester, Some("Needs a decision".into()))
        .unwrap();
    let mut request = request(project, requester, task);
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
    create(store, requester, request).unwrap();
    result
}

fn answer(decision: DecisionId, option: DecisionOptionId, wake: WakeId) -> AnswerDecisionInput {
    let mut input = manual_answer(decision, option, Some(wake));
    input.answer.payload = DecisionResponsePayload::ResolveBlock {
        answer: "Proceed with the reviewed remediation".into(),
    };
    input
}

fn history(store: &Store, project: ProjectId, decision: DecisionId) -> DecisionHistoryPage {
    store
        .decision_history_page(&[project], false, Some(project), decision, None, 10)
        .unwrap()
}

#[test]
fn resolve_block_rejects_changed_blocker_without_answer_event_or_wake() {
    let (_directory, store, project, owner, task) = setup();
    let (decision, option) = blocked_decision(&store, project, owner, task);
    store.set_task_blocked(task, owner, None).unwrap();
    let before = store.work_snapshot(project, task, 10).unwrap();
    let profile_before = store.user_profile().unwrap();
    let history_before = history(&store, project, decision);
    let answer = answer(decision, option, WakeId::new());
    assert!(matches!(
        store.answer_decision(answer.clone()),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::BlockerChanged
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert_eq!(pending_wakes(&store, project).unwrap(), Vec::new());
    assert_eq!(store.user_profile().unwrap(), profile_before);
    assert_eq!(history(&store, project, decision), history_before);
    assert_eq!(
        decision_record(&store, project, decision)
            .snapshot
            .request
            .state,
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
    assert_eq!(pending_wakes(&store, project).unwrap().len(), 1);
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
    let (_directory, store, project, owner, task) = setup();
    let wake = WakeId::new();
    let (decision, option) = blocked_decision(&store, project, owner, task);
    store
        .answer_decision(answer(decision, option, wake))
        .unwrap();
    let (decision, option) = blocked_decision(&store, project, owner, task);
    let before = store.work_snapshot(project, task, 10).unwrap();
    assert!(
        store
            .answer_decision(answer(decision, option, wake))
            .is_err()
    );
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert_eq!(pending_wakes(&store, project).unwrap().len(), 1);
    let record = decision_record(&store, project, decision);
    assert_eq!(record.snapshot.request.state, DecisionState::Open);
    assert!(record.answer.is_none());
}
