use crate::{
    ask_user, create_project, decision_request, host_wakes, manual_answer, new_run, open_store,
};
use hull_core::{
    Actor, DecisionActivityKind, DecisionId, DecisionInboxFilter, DecisionOptionId, DecisionScope,
    ProjectId, RunId, RunState, RunTarget, SeatId, WakeId, WakeStopReason,
};
use hull_store::{DecisionReadScope, Store, StoreError};
use tempfile::TempDir;

mod away_authority;

struct HostDecision {
    run: RunId,
    id: DecisionId,
    option: DecisionOptionId,
    owner: SeatId,
}

fn create_host_tool_decision(store: &Store) -> HostDecision {
    let owner = SeatId::HULL_LEAD;
    let run = new_run(RunTarget::Host, owner);
    store.begin_run(&run).unwrap();
    let request = decision_request(DecisionScope::Host, owner, None);
    let decision = HostDecision {
        run: run.id,
        id: request.id,
        option: request.response_options[0].id,
        owner,
    };
    store
        .create_decision_for_run(hull_store::CreateDecisionForRunInput {
            source: ask_user(store, run.id, request.id),
            actor: Actor::Seat(owner),
            owner,
            request,
            about_seat: None,
        })
        .unwrap();
    decision
}

fn finish(store: &Store, decision: &HostDecision, state: RunState) {
    store
        .finish_run(decision.run, state, decision.owner, None)
        .unwrap();
}

#[test]
fn host_inbox_cursor_requires_host_authorization() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let first = create_host_tool_decision(&store);
    finish(&store, &first, RunState::Completed);
    assert!(matches!(
        store.get_decision(DecisionReadScope::new(&[], false, None), first.id),
        Err(StoreError::Read(hull_store::ReadErrorKind::LimitExceeded))
    ));
    let record = store
        .get_decision(DecisionReadScope::new(&[], true, None), first.id)
        .unwrap();
    assert_eq!(record.snapshot.request.scope, DecisionScope::Host);
    let history = store
        .decision_history_page(&[], true, None, first.id, None, 10)
        .unwrap();
    assert_eq!(history.items.len(), 1);
    assert_eq!(history.items[0].kind, DecisionActivityKind::Opened);
    let second = create_host_tool_decision(&store);
    let read = |projects: &[ProjectId], host, after| {
        store.decision_inbox_page(projects, host, DecisionInboxFilter::WaitingOnYou, after, 1)
    };
    let page = read(&[], true, None).unwrap();
    let cursor = page.next_after_id.unwrap();
    let remaining = read(&[], true, Some(cursor)).unwrap();
    let mut ids = vec![
        page.decisions[0].request.id,
        remaining.decisions[0].request.id,
    ];
    ids.sort_unstable();
    let mut expected = vec![first.id, second.id];
    expected.sort_unstable();
    assert_eq!(ids, expected);
    let project = create_project(&store, directory.path());
    assert!(matches!(
        read(&[project], false, Some(cursor)),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
}

fn answer(store: &Store, decision: &HostDecision) {
    let answer = manual_answer(decision.id, decision.option, Some(WakeId::new()));
    store.answer_decision(answer.clone()).unwrap();
    store.answer_decision(answer).unwrap();
}

#[test]
fn an_answer_is_queued_once_and_consumed_by_its_turn() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let decision = create_host_tool_decision(&store);
    answer(&store, &decision);
    assert!(store.ready_continuations().unwrap().is_empty());
    finish(&store, &decision, RunState::Completed);
    let mut queued = store.ready_continuations().unwrap();
    assert_eq!(queued.len(), 1);
    let queued = queued.remove(0);
    let admit = |store: &Store| {
        store.admit_generate(
            &new_run(RunTarget::Host, decision.owner),
            hull_store::GenerateAdmissionOptions {
                initial_user_turn: queued.user_message.as_ref(),
                pending_message: Some(&queued),
                ..Default::default()
            },
        )
    };
    admit(&store).unwrap();
    assert!(store.ready_continuations().unwrap().is_empty());
    drop(store);
    assert!(admit(&open_store(&directory)).is_err());
}

#[test]
fn a_stopped_hull_turn_never_gets_its_answer_and_the_question_says_so() {
    for answer_first in [true, false] {
        let directory = TempDir::new().unwrap();
        let store = open_store(&directory);
        let decision = create_host_tool_decision(&store);
        if answer_first {
            answer(&store, &decision);
        }
        finish(&store, &decision, RunState::Interrupted);
        if !answer_first {
            answer(&store, &decision);
        }
        assert!(store.ready_continuations().unwrap().is_empty());
        let record = store
            .get_decision(DecisionReadScope::new(&[], true, None), decision.id)
            .unwrap();
        assert_eq!(
            record.continuation_stop,
            Some(WakeStopReason::SourceInterrupted)
        );
    }
}
