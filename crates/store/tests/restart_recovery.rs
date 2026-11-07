use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash, OwnerFence, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId, SourceRevision,
    TaskId, Timestamp,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn setup(store: &Store) -> (ProjectId, RunId, OwnerFence, AttemptRouteSnapshot) {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Restart recovery project")
        .unwrap();
    let seat = SeatId::new();
    store
        .create_seat(CommandId::new(), project, seat, "Restart worker", "worker")
        .unwrap();
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Crash recovery",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let fence = store
        .acquire_owner(
            project,
            seat,
            "restart-recovery-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence;
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"instructions"),
    );
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        vec![source_revision.clone()],
    );
    let run = context.run;
    store.begin_run(context).unwrap();
    let route = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "fixture-model".into(),
        source_revision,
        credential_ref: None,
    };
    (project, run, fence, route)
}

#[test]
fn interrupted_run_persists_and_only_explicit_new_attempt_restarts_it() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, fence, route) = setup(&store);
    let first = AttemptId::new();
    store
        .start_attempt(run, first, route.clone(), None)
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            first,
            AttemptState::Interrupted,
            fence.seat,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run, RunState::Interrupted, fence.seat)
        .unwrap();
    drop(store);
    let store = Store::open(&database).unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert!(
        snapshot
            .runs
            .iter()
            .any(|r| r.context.run == run && r.state == RunState::Interrupted)
    );
    assert!(
        snapshot
            .attempts
            .iter()
            .any(|a| a.run == run && a.attempt == first && a.state == AttemptState::Interrupted)
    );
    assert!(
        store
            .recovery_snapshot(project)
            .unwrap()
            .runs
            .iter()
            .any(|r| r.context.run == run && r.state == RunState::Interrupted)
    );
    assert!(matches!(
        store.transition_run(CommandId::new(), run, RunState::Running, fence.seat),
        Err(StoreError::InvalidTransition)
    ));
    let retry = AttemptId::new();
    store.start_attempt(run, retry, route, None).unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert!(
        snapshot
            .runs
            .iter()
            .any(|r| r.context.run == run && r.state == RunState::Running)
    );
    assert!(
        snapshot
            .attempts
            .iter()
            .any(|a| a.run == run && a.attempt == first && a.state == AttemptState::Interrupted)
    );
    assert!(
        snapshot
            .attempts
            .iter()
            .any(|a| a.run == run && a.attempt == retry && a.state == AttemptState::Running)
    );
    drop(store);
    let store = Store::open(&database).unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert!(
        snapshot
            .attempts
            .iter()
            .any(|a| { a.run == run && a.attempt == retry && a.state == AttemptState::Running })
    );
    store
        .transition_attempt(
            CommandId::new(),
            run,
            retry,
            AttemptState::Completed,
            fence.seat,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run, RunState::Completed, fence.seat)
        .unwrap();
    drop(store);
    let reopened = Store::open(&database).unwrap();
    assert!(
        reopened
            .startup_snapshot(project, 100)
            .unwrap()
            .runs
            .iter()
            .any(|r| r.context.run == run && r.state == RunState::Completed)
    );
}

#[test]
fn interrupted_attempt_with_running_run_remains_recoverable_after_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, fence, route) = setup(&store);
    let attempt = AttemptId::new();
    store.start_attempt(run, attempt, route, None).unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Interrupted,
            fence.seat,
        )
        .unwrap();
    drop(store);
    let store = Store::open(&database).unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert!(
        snapshot
            .runs
            .iter()
            .any(|r| r.context.run == run && r.state == RunState::Running)
    );
    assert!(
        snapshot
            .attempts
            .iter()
            .any(|a| a.run == run && a.attempt == attempt && a.state == AttemptState::Interrupted)
    );
}

#[test]
fn interrupted_run_cannot_start_without_an_interrupted_attempt() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let (_, run, fence, route) = setup(&store);
    store
        .transition_run(CommandId::new(), run, RunState::Interrupted, fence.seat)
        .unwrap();
    assert!(matches!(
        store.start_attempt(run, AttemptId::new(), route, None),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn unsettled_effect_keeps_interrupted_run_recovery_required_and_blocks_retry() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, fence, route) = setup(&store);
    let attempt = AttemptId::new();
    store
        .start_attempt(run, attempt, route.clone(), None)
        .unwrap();
    let effect = hull_core::EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            hull_core::ToolCallId::new(),
            "fixture_tool",
            ContentHash::sha256(b"arguments"),
            fence.seat,
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Interrupted,
            fence.seat,
        )
        .unwrap();
    assert!(matches!(
        store.transition_run(CommandId::new(), run, RunState::Interrupted, fence.seat),
        Err(StoreError::InvalidTransition)
    ));
    assert!(matches!(
        store.start_attempt(run, AttemptId::new(), route, None),
        Err(StoreError::InvalidTransition)
    ));
    drop(store);
    let store = Store::open(&database).unwrap();
    let snapshot = store.recovery_snapshot(project).unwrap();
    assert!(
        snapshot
            .runs
            .iter()
            .any(|r| r.context.run == run && r.state == RunState::Running)
    );
    assert!(snapshot.effects.iter().any(|e| e.effect == effect));
}
