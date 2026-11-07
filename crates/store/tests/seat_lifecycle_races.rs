use hull_core::{
    AttemptId, AttemptRouteSnapshot, CommandId, ContentHash, EffectId, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId,
    Timestamp, ToolCallId,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

#[test]
fn startup_snapshot_rejects_effect_overflow_against_remaining_global_cap() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("lifecycle-race.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let source = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"Lifecycle race source"),
    );
    store
        .create_project(CommandId::new(), project, "snapshot cap")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    store
        .acquire_owner(
            project,
            seat,
            "snapshot-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "task",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    store
        .begin_run(RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![source.clone()],
        ))
        .unwrap();
    store
        .start_attempt(
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "qa-provider".to_owned(),
                route: "qa-route".to_owned(),
                model: "qa-model".to_owned(),
                source_revision: source,
                credential_ref: None,
            },
            None,
        )
        .unwrap();
    let baseline = store.startup_snapshot(project, 100).unwrap();
    let baseline_records = baseline.runs.len()
        + baseline.attempts.len()
        + baseline.unsettled_effects.len()
        + baseline.obligations.len()
        + baseline.wakes.len()
        + baseline.owners.len()
        + baseline.seats.len()
        + baseline.human_control_leases.len();
    for _ in 0..2 {
        store
            .record_effect_intent(
                CommandId::new(),
                run,
                attempt,
                EffectId::new(),
                ToolCallId::new(),
                "lifecycle-race-effect",
                ContentHash::sha256(b"arguments"),
                seat,
            )
            .unwrap();
    }
    assert!(matches!(
        store.startup_snapshot(project, baseline_records + 1),
        Err(StoreError::LimitExceeded)
    ));
    assert_eq!(
        store
            .startup_snapshot(project, baseline_records + 2)
            .unwrap()
            .unsettled_effects
            .len(),
        2
    );
}
