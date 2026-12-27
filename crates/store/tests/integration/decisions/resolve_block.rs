use super::*;
use crate::queued_answers;
use hull_core::{
    BlockedWorkContext, BlockedWorkItem, DecisionHistoryPage, DecisionOptionId,
    DecisionQuestionKind, DecisionResponseKind, DecisionResponsePayload,
};
use hull_store::AnswerDecisionInput;

fn blocked_decision(
    store: &Store,
    project: ProjectId,
    requester: SeatId,
    task: TaskId,
) -> (DecisionId, DecisionOptionId) {
    blocked_decision_in(store, Scope::of_project(project), requester, task)
}

fn blocked_decision_in(
    store: &Store,
    scope: Scope,
    requester: SeatId,
    task: TaskId,
) -> (DecisionId, DecisionOptionId) {
    store
        .set_task_blocked(task, requester, Some("Needs a decision".into()))
        .unwrap();
    let mut request = request(scope.project(), requester, task);
    request.scope = DecisionScope::Project(scope);
    request.question_kind = DecisionQuestionKind::ResolveBlock;
    request.blocked = BlockedWorkContext {
        items: vec![BlockedWorkItem {
            task: Some(task),
            scope,
            summary: "Resolve the blocked obligation".into(),
        }],
        summary: "One blocked obligation".into(),
    };
    request.response_options[0].response = DecisionResponseKind::ResolveBlock;
    let result = (request.id, request.response_options[0].id);
    create(store, requester, request).unwrap();
    result
}

fn answer(decision: DecisionId, option: DecisionOptionId) -> AnswerDecisionInput {
    let mut input = manual_answer(decision, option);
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
    let answer = answer(decision, option);
    assert!(matches!(
        store.answer_decision(answer.clone()),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::BlockerChanged
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert!(queued_answers(&store, Some(project)).is_empty());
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
    assert_eq!(queued_answers(&store, Some(project)).len(), 1);
    assert_eq!(
        store
            .work_snapshot(project, task, 10)
            .unwrap()
            .blocked_reason,
        None
    );
}

#[test]
fn deleting_a_mission_says_its_unread_answer_will_not_arrive() {
    let (_directory, store, project, owner, _) = setup();
    let mission = hull_core::MissionId::new();
    store
        .create_mission(hull_core::CreateMissionInput {
            project,
            mission,
            name: "Mission".into(),
            goal: None,
            done_condition: None,
        })
        .unwrap();
    let (task, scope) = (TaskId::new(), Scope::new(project, Some(mission)));
    store
        .create_work(hull_core::CreateWorkInput {
            scope,
            ..crate::work(project, task, owner)
        })
        .unwrap();
    let (decision, option) = blocked_decision_in(&store, scope, owner, task);
    store.answer_decision(answer(decision, option)).unwrap();
    store.delete_mission(project, mission).unwrap();
    assert_eq!(
        decision_record(&store, project, decision).continuation_stop,
        Some(hull_core::ContinuationStop::Cancelled)
    );
}
