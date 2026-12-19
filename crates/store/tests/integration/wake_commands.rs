use hull_core::{ProjectId, RunId, RunTarget, SeatId, TaskId, Timestamp};
use hull_store::Store;

#[test]
fn stopped_shell_reservation_stays_stopped_when_a_late_worker_persists() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    store
        .create_project(project, "Project", &project_root)
        .unwrap();
    store
        .create_seat(project, seat, "Worker", "worker")
        .unwrap();
    store.create_task(project, task, "Task", seat).unwrap();
    let source_run = RunId::new();
    crate::begin_run(
        &store,
        source_run,
        RunTarget::Project { project, task },
        seat,
    );

    store
        .reserve_shell_completion_wake(Some(project), Some(task), seat, source_run, "shell")
        .unwrap();
    store.stop_shell_completion_wake("shell").unwrap();
    store
        .create_shell_completion_wake_batch(
            Some(project),
            Some(task),
            seat,
            source_run,
            &["shell".into()],
            r#"{"kind":"shell_completion","results":[]}"#,
        )
        .unwrap();

    assert!(
        store
            .pending_wakes_due(project, Timestamp::now(), 10)
            .unwrap()
            .is_empty(),
        "a worker that completed after cancellation must not revive its wake"
    );
}
