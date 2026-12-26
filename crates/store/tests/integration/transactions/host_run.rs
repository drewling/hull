use crate::{
    admit_wake, ask_user, create_project, decision_request, host_wakes, manual_answer, new_run,
    open_store,
};
use hull_core::{
    Actor, DecisionActivityKind, DecisionId, DecisionInboxFilter, DecisionOptionId, DecisionScope,
    ProjectId, RunId, RunState, RunTarget, SeatId, Timestamp, WakeFailure, WakeId, WakeStopReason,
    WakeTarget,
};
use hull_store::{DecisionReadScope, Store, StoreError, WakeIntent};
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

fn create_answered_host_wake(store: &Store) -> (HostDecision, WakeId) {
    let decision = create_host_tool_decision(store);
    let wake = WakeId::new();
    store
        .answer_decision(manual_answer(decision.id, decision.option, Some(wake)))
        .unwrap();
    (decision, wake)
}

fn pending_host_wake(store: &Store) -> WakeIntent {
    let mut wakes = host_wakes(store);
    assert_eq!(wakes.len(), 1);
    wakes.remove(0)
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

#[test]
fn answered_host_wake_is_admitted_once_and_cannot_be_replayed_after_reopen() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let (decision, id) = create_answered_host_wake(&store);
    finish(&store, &decision, RunState::Completed);
    let wake = pending_host_wake(&store);
    assert_eq!(wake.id, id);
    let resumed = new_run(RunTarget::Host, decision.owner);
    admit_wake(&store, &resumed, &wake).unwrap();
    assert!(host_wakes(&store).is_empty());
    drop(store);

    let replay = new_run(RunTarget::Host, decision.owner);
    assert!(matches!(
        admit_wake(&open_store(&directory), &replay, &wake),
        Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
    ));
}

fn interrupted_host_fixture() -> (TempDir, Store, HostDecision, WakeIntent) {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let (decision, _) = create_answered_host_wake(&store);
    finish(&store, &decision, RunState::Interrupted);
    let wake = pending_host_wake(&store);
    (directory, store, decision, wake)
}

#[test]
fn host_interrupted_stop_rejects_forged_fields() {
    let (_directory, store, decision, wake) = interrupted_host_fixture();
    let forged_target = |target| WakeIntent {
        target,
        ..wake.clone()
    };
    let mut forged_decision = wake.clone();
    forged_decision.decision = Some(DecisionId::new());
    let mut forged_revision = wake.clone();
    forged_revision.revision += 1;
    for forged in [
        forged_target(WakeTarget::Host {
            source_run: RunId::new(),
            seat: decision.owner,
        }),
        forged_target(WakeTarget::Host {
            source_run: decision.run,
            seat: SeatId::new(),
        }),
        forged_target(WakeTarget::ProjectChat {
            project: ProjectId::new(),
            source_run: decision.run,
            seat: decision.owner,
        }),
        forged_decision,
        forged_revision,
    ] {
        assert!(matches!(
            store.stop_interrupted_chat_wake(&forged),
            Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
        ));
        assert_eq!(pending_host_wake(&store), wake);
    }
}

#[test]
fn host_interrupted_stop_is_terminal_and_survives_reopen() {
    let (directory, store, decision, wake) = interrupted_host_fixture();
    store.stop_interrupted_chat_wake(&wake).unwrap();
    assert!(matches!(
        store.stop_interrupted_chat_wake(&wake),
        Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
    ));
    assert!(host_wakes(&store).is_empty());
    drop(store);
    let record = open_store(&directory)
        .get_decision(DecisionReadScope::new(&[], true, None), decision.id)
        .unwrap();
    assert_eq!(
        record.continuation_stop,
        Some(WakeStopReason::SourceInterrupted)
    );
}

#[test]
fn host_wake_defer_and_stop_check_scope_and_revision() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store, directory.path());
    let (decision, wake) = create_answered_host_wake(&store);
    let defer = |project, revision| {
        store.defer_wake(
            project,
            wake,
            decision.owner,
            revision,
            Timestamp::now(),
            WakeFailure::Transient,
        )
    };
    let stop = || {
        store.stop_wake(
            None,
            wake,
            decision.owner,
            1,
            WakeStopReason::AttemptsExhausted,
            WakeFailure::Transient,
        )
    };
    defer(None, 0).unwrap();
    assert!(matches!(
        defer(None, 0),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    assert!(matches!(
        defer(Some(project), 1),
        Err(StoreError::Project(hull_store::ProjectErrorKind::NotFound))
    ));
    stop().unwrap();
    assert!(matches!(
        stop(),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    assert!(matches!(
        defer(None, 2),
        Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
    ));
}
