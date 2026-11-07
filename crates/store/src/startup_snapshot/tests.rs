use super::{Store, StoreError};
use crate::{
    AttemptId, AttemptRecord, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash,
    CreateWorkInput, ProjectId, ProjectRelativePath, RunContext, RunId, RunRecord, RunState, Scope,
    SeatId, SourceRevision, TaskId, Timestamp,
};
use rusqlite::params;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

struct RecoveryFixture {
    _directory: tempfile::TempDir,
    store: Store,
    project: ProjectId,
    task: TaskId,
    owner: crate::OwnerFence,
    running_context: RunContext,
    running_attempt: AttemptId,
    route: AttemptRouteSnapshot,
}

#[test]
fn startup_and_generation_snapshots_handle_long_history_and_retry_state() {
    let fixture = recovery_fixture();
    let (snapshot, new_run) = assert_clone_write_waits_for_snapshot(&fixture);

    assert_eq!(
        snapshot.runs,
        vec![RunRecord {
            context: fixture.running_context.clone(),
            state: RunState::Running,
        }]
    );
    assert_eq!(
        snapshot.attempts,
        vec![AttemptRecord {
            run: fixture.running_context.run,
            attempt: fixture.running_attempt,
            state: AttemptState::Running,
            route: fixture.route.clone(),
            owner: fixture.owner,
        }]
    );
    assert!(snapshot.unsettled_effect_runs.is_empty());
    assert_generation_retry_snapshot_selection(&fixture);
    let next_snapshot = fixture
        .store
        .startup_recovery_snapshot(fixture.project)
        .unwrap();
    assert!(
        next_snapshot
            .runs
            .iter()
            .any(|record| record.context.run == new_run)
    );
    assert_eq!(
        fixture
            .store
            .run_record(fixture.project, new_run)
            .unwrap()
            .unwrap()
            .context
            .run,
        new_run
    );
    assert_eq!(
        fixture
            .store
            .latest_run_for_task(fixture.project, fixture.task)
            .unwrap()
            .unwrap()
            .context
            .run,
        new_run
    );
    let missing_task = TaskId::new();
    assert!(
        fixture
            .store
            .latest_run_for_task(fixture.project, missing_task)
            .unwrap()
            .is_none()
    );
    let latest_runs = fixture
        .store
        .latest_runs_for_tasks(fixture.project, &[fixture.task, missing_task])
        .unwrap();
    assert_eq!(latest_runs.len(), 1);
    assert_eq!(latest_runs[0].context.run, new_run);
    assert!(matches!(
        fixture.store.startup_snapshot(fixture.project, 10_000),
        Err(StoreError::LimitExceeded)
    ));
    let lifecycle_records = fixture
        .store
        .seat_lifecycle_records(fixture.project, 1)
        .unwrap();
    assert_eq!(lifecycle_records.len(), 1);
    assert_eq!(lifecycle_records[0].seat, fixture.owner.seat);
    let idle = fixture
        .store
        .seat_idle_snapshot(fixture.project, fixture.owner.seat, Timestamp::now(), 16)
        .unwrap();
    assert_eq!(idle.running_runs, 2); // Original run plus the concurrent write after the snapshot.
    assert_eq!(idle.running_attempts, 1);
    assert_eq!(idle.unsettled_effects, 0);
    assert_eq!(idle.pending_obligations, 1);
    assert_eq!(idle.eligible_wakes, 0);
}

fn assert_generation_retry_snapshot_selection(fixture: &RecoveryFixture) {
    let retry_snapshot = fixture
        .store
        .generation_retry_snapshot(
            fixture.project,
            fixture.running_context.run,
            fixture.running_attempt,
        )
        .unwrap();
    let running_run = RunRecord {
        context: fixture.running_context.clone(),
        state: RunState::Running,
    };
    let running_attempt = AttemptRecord {
        run: fixture.running_context.run,
        attempt: fixture.running_attempt,
        state: AttemptState::Running,
        route: fixture.route.clone(),
        owner: fixture.owner,
    };
    assert_eq!(retry_snapshot.run, Some(running_run));
    assert_eq!(
        retry_snapshot.requested_attempt,
        Some(running_attempt.clone())
    );
    assert_eq!(retry_snapshot.latest_attempt, Some(running_attempt.clone()));

    let latest_attempt_id = AttemptId::new();
    fixture
        .store
        .inner
        .connection
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,owner_generation)
             VALUES(?1,?2,'interrupted',?3,?4,?5)",
            params![
                fixture.running_context.run.to_string(),
                latest_attempt_id.to_string(),
                serde_json::to_string(&fixture.route).unwrap(),
                fixture.owner.seat.to_string(),
                i64::try_from(fixture.owner.generation.get()).unwrap(),
            ],
        )
        .unwrap();
    let latest_attempt = AttemptRecord {
        run: fixture.running_context.run,
        attempt: latest_attempt_id,
        state: AttemptState::Interrupted,
        route: fixture.route.clone(),
        owner: fixture.owner,
    };
    let retry_snapshot = fixture
        .store
        .generation_retry_snapshot(
            fixture.project,
            fixture.running_context.run,
            fixture.running_attempt,
        )
        .unwrap();
    assert_eq!(retry_snapshot.requested_attempt, Some(running_attempt));
    assert_eq!(retry_snapshot.latest_attempt, Some(latest_attempt.clone()));

    let retry_snapshot = fixture
        .store
        .generation_retry_snapshot(
            fixture.project,
            fixture.running_context.run,
            AttemptId::new(),
        )
        .unwrap();
    assert_eq!(retry_snapshot.requested_attempt, None);
    assert_eq!(retry_snapshot.latest_attempt, Some(latest_attempt));

    let foreign_project = ProjectId::new();
    fixture
        .store
        .create_project(CommandId::new(), foreign_project, "another project")
        .unwrap();
    let retry_snapshot = fixture
        .store
        .generation_retry_snapshot(
            foreign_project,
            fixture.running_context.run,
            fixture.running_attempt,
        )
        .unwrap();
    assert_eq!(retry_snapshot.run, None);
    assert_eq!(retry_snapshot.requested_attempt, None);
    assert_eq!(retry_snapshot.latest_attempt, None);
}

fn recovery_fixture() -> RecoveryFixture {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("recovery.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(CommandId::new(), project, "paged recovery")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Historical work".into(),
            outcome: "Recover the newest run".into(),
            done_condition: "A recovery snapshot finds it".into(),
            first_obligation: hull_core::QueueItemId::new(),
            owner: seat,
            source_revision: None,
        })
        .unwrap();

    let lease = store
        .acquire_owner(
            project,
            seat,
            "recovery-scan-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap();
    let owner = lease.fence;
    let running_attempt = AttemptId::new();
    let route = fixture_route();
    let running_context =
        seed_recovery_history(&store, project, seat, task, owner, running_attempt, &route);
    RecoveryFixture {
        _directory: directory,
        store,
        project,
        task,
        owner,
        running_context,
        running_attempt,
        route,
    }
}

fn seed_recovery_history(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    owner: crate::OwnerFence,
    running_attempt: AttemptId,
    route: &AttemptRouteSnapshot,
) -> RunContext {
    let mut running_context = None;
    {
        let mut connection = store.inner.connection.lock().unwrap();
        let transaction = connection.transaction().unwrap();
        for index in 0..10_001 {
            let run = RunId::new();
            let context = RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                owner,
                Vec::new(),
            );
            let state = if index == 10_000 {
                running_context = Some(context.clone());
                "running"
            } else {
                "completed"
            };
            transaction
                .execute(
                    "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation)
                     VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![
                        run.to_string(),
                        project.to_string(),
                        task.to_string(),
                        serde_json::to_string(&context).unwrap(),
                        state,
                        seat.to_string(),
                        1_i64,
                    ],
                )
                .unwrap();
            if index == 10_000 {
                transaction
                    .execute(
                        "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,owner_generation)
                         VALUES(?1,?2,'running',?3,?4,?5)",
                        params![
                            run.to_string(),
                            running_attempt.to_string(),
                            serde_json::to_string(&route).unwrap(),
                            owner.seat.to_string(),
                            i64::try_from(owner.generation.get()).unwrap(),
                        ],
                    )
                    .unwrap();
            }
        }
        transaction.commit().unwrap();
    }
    running_context.unwrap()
}

fn fixture_route() -> AttemptRouteSnapshot {
    AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "fixture-model".into(),
        source_revision: SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"fixture route"),
        ),
        credential_ref: None,
    }
}

fn assert_clone_write_waits_for_snapshot(
    fixture: &RecoveryFixture,
) -> (super::StartupRecoverySnapshot, RunId) {
    let writer_store = fixture.store.clone();
    let (writer_started, started_rx) = mpsc::channel();
    let (writer_finished, finished_rx) = mpsc::channel();
    let mut writer = None;
    let mut triggered = false;
    let snapshot = fixture
        .store
        .startup_recovery_snapshot_with_hook(fixture.project, || {
            if triggered {
                return;
            }
            triggered = true;
            let writer_store = writer_store.clone();
            let run = RunId::new();
            let project = fixture.project;
            let context = RunContext::new(
                run,
                fixture.task,
                Scope::new(project, None, None).unwrap(),
                fixture.owner,
                Vec::new(),
            );
            let writer_started = writer_started.clone();
            let writer_finished = writer_finished.clone();
            writer = Some(thread::spawn(move || {
                writer_started.send(()).unwrap();
                let result = writer_store.begin_run(CommandId::new(), context);
                writer_finished.send((run, result.is_ok())).unwrap();
            }));
            started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            thread::sleep(Duration::from_millis(20));
            assert!(finished_rx.try_recv().is_err());
        })
        .unwrap();
    let (new_run, write_succeeded) = finished_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        write_succeeded,
        "retained clone writer should proceed after the read commits"
    );
    writer.unwrap().join().unwrap();
    assert_eq!(snapshot.runs.len(), 1);
    (snapshot, new_run)
}
