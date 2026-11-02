use std::{collections::HashMap, fs, path::Path};

use crate::{Runtime, RuntimeCommand, ShutdownMode, Store};
use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId, SourceRevision,
    TaskId, Timestamp, WakeId,
};
use tokio::time::{Duration, Instant};

struct AbandonedForeground {
    runtime: Runtime,
    project: ProjectId,
    run: RunId,
    attempt: AttemptId,
}

async fn create_abandoned_foreground(directory: &Path) -> AbandonedForeground {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let runtime = Runtime::new(
        Store::open(directory.join("hull.sqlite")).expect("open test Store"),
        directory.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .expect("construct test Runtime without providers");

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Foreground recovery fixture".into(),
            root: Some(directory.to_path_buf()),
        })
        .await
        .expect("create project");
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Worker".into(),
            role: "worker".into(),
        })
        .await
        .expect("create seat");
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Recover abandoned foreground work".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .expect("create task");

    seed_running_attempt(&runtime, project, seat, task, run, attempt).await;
    expire_owner_lease(directory, seat);

    AbandonedForeground {
        runtime,
        project,
        run,
        attempt,
    }
}

async fn seed_running_attempt(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
) {
    let now = Timestamp::now();
    let holder = format!("foreground-recovery-{run}");
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            holder,
            Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(1)),
        )
        .await
        .expect("acquire initial run owner");
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("route.toml").expect("valid route path"),
        ContentHash::sha256(b"synthetic route"),
    );
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).expect("valid project scope"),
        lease.fence,
        vec![source_revision.clone()],
    );
    let route = AttemptRouteSnapshot {
        provider: "synthetic-provider".into(),
        route: "synthetic-route".into(),
        model: "not-dispatched".into(),
        source_revision,
        credential_ref: None,
    };
    let operation = runtime
        .begin_project_operation(project)
        .await
        .expect("begin project operation");
    let operation_ref = operation.reference();
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context, &operation_ref)?;
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                route,
                lease.fence,
                &operation_ref,
            )?;
            Ok(())
        })
        .await
        .expect("seed persisted running state without submitting Generate");
    drop(operation);
}

fn expire_owner_lease(directory: &Path, seat: SeatId) {
    // A killed foreground process leaves its owner row behind until the lease expires.
    let database = rusqlite::Connection::open(directory.join("hull.sqlite"))
        .expect("open the isolated test Store database");
    let expired_at = Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::seconds(1))
        .as_utc()
        .to_rfc3339();
    let updated = database
        .execute(
            "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
            rusqlite::params![expired_at, seat.to_string()],
        )
        .expect("expire the simulated crashed owner's lease");
    assert_eq!(
        updated, 1,
        "the running attempt must retain its owner lease"
    );
}

#[tokio::test]
async fn foreground_wake_backoff_skips_only_claimed_work_and_does_not_block_shutdown() {
    let now = Instant::now();
    let claimed_wake = WakeId::new();
    let other_wake = WakeId::new();
    let retry_after = HashMap::from([(claimed_wake, now + Duration::from_secs(30))]);

    let due_wakes = [claimed_wake, other_wake];
    let dispatchable: Vec<_> = due_wakes
        .into_iter()
        .filter(|wake| !super::pipe::wake_is_in_retry_backoff(&retry_after, *wake, now))
        .collect();
    assert_eq!(dispatchable, [other_wake]);

    let keep_running =
        super::pipe::wait_for_foreground_tick_or_shutdown(std::future::ready(Ok(())))
            .await
            .expect("shutdown signal is handled");
    assert!(
        !keep_running,
        "shutdown wins without waiting for wake cooldown"
    );
}

#[tokio::test]
async fn foreground_route_load_failure_is_reported_before_startup_reconciliation() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    fs::write(directory.path().join("provider-routes.json"), "{")
        .expect("write malformed route configuration");
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).expect("open test Store"),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .expect("construct test Runtime");

    let error = crate::cli::run_foreground(
        &runtime,
        hull_core::ProjectId::new(),
        directory.path(),
        None,
    )
    .await
    .expect_err("malformed host routes must fail before lifecycle startup");
    assert!(error.to_string().starts_with("load host provider routes:"));

    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime workers after startup failure");
}

#[tokio::test]
async fn foreground_startup_interrupts_an_expired_owner_attempt_without_provider_dispatch() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let fixture = create_abandoned_foreground(directory.path()).await;
    let project = fixture.project;
    let run = fixture.run;
    let attempt = fixture.attempt;
    let runtime = fixture.runtime;
    let foreground_runtime = runtime.clone();
    let data_dir = directory.path().to_path_buf();
    let mut foreground = tokio::spawn(async move {
        crate::cli::run_foreground(&foreground_runtime, project, &data_dir, None).await
    });
    let recovered =
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = runtime
                    .startup_snapshot(project, 100)
                    .await
                    .expect("read recovery snapshot");
                if snapshot.runs.iter().any(|record| {
                    record.context.run == run && record.state == RunState::Interrupted
                }) {
                    break snapshot;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("foreground startup should reconcile the abandoned run");

    assert!(recovered.attempts.iter().any(|record| {
        record.run == run && record.attempt == attempt && record.state == AttemptState::Interrupted
    }));
    assert_eq!(recovered.unsettled_effects, Vec::new());
    assert!(
        tokio::time::timeout(Duration::from_millis(10), &mut foreground)
            .await
            .is_err(),
        "hull run should remain active after startup recovery"
    );
    foreground.abort();
    let _ = foreground.await;
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime after stopping foreground task");
}
