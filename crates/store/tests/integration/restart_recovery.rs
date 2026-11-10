use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash, EffectId, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId, SourceRevision,
    TaskId, ToolCallId,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn setup(store: &Store) -> (ProjectId, RunId, SeatId, AttemptRouteSnapshot) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Restart recovery",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Work",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"instructions"),
    );
    let run = RunId::new();
    store
        .begin_run(RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![source_revision.clone()],
        ))
        .unwrap();
    let route = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "fixture-model".into(),
        source_revision,
        credential_ref: None,
    };
    (project, run, seat, route)
}

#[test]
fn interrupted_run_survives_reopen_and_can_restart() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, owner, route) = setup(&store);
    let attempt = AttemptId::new();
    store
        .start_attempt(run, attempt, route.clone(), None)
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Interrupted,
            owner,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run, RunState::Interrupted, owner)
        .unwrap();
    drop(store);
    let store = Store::open(&database).unwrap();
    assert!(
        store
            .startup_snapshot(project, 100)
            .unwrap()
            .runs
            .iter()
            .any(|r| r.context.run == run && r.state == RunState::Interrupted)
    );
    store
        .start_attempt(run, AttemptId::new(), route, None)
        .unwrap();
    assert!(
        store
            .startup_snapshot(project, 100)
            .unwrap()
            .runs
            .iter()
            .any(|r| r.context.run == run && r.state == RunState::Running)
    );
}

#[test]
fn unsettled_effect_survives_reopen_and_blocks_retry() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, owner, route) = setup(&store);
    let attempt = AttemptId::new();
    store
        .start_attempt(run, attempt, route.clone(), None)
        .unwrap();
    let effect = EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            ToolCallId::new(),
            "fixture_tool",
            ContentHash::sha256(b"arguments"),
            owner,
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Interrupted,
            owner,
        )
        .unwrap();
    assert!(matches!(
        store.start_attempt(run, AttemptId::new(), route, None),
        Err(StoreError::InvalidTransition)
    ));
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
            .unsettled_effects
            .iter()
            .any(|e| e.effect == effect)
    );
}
