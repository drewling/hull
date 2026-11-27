use super::*;
use hull_core::{CreateRoutineInput, EditRoutineInput, RoutineRevision, ValidatedZone};

#[test]
fn daily_catch_up_runs_once_after_scheduler_restart() {
    assert_catch_up_runs_once(false);
}

#[test]
fn monthly_catch_up_runs_once_after_scheduler_restart() {
    assert_catch_up_runs_once(true);
}

fn assert_catch_up_runs_once(monthly: bool) {
    let fixture = RoutineProofFixture::with_declared_result(true);
    fixture.executor.block_on(async {
        let routine = create_routine_via_lead(&fixture).await;
        make_overdue(&fixture, routine, monthly).await;
        let interval = AwayIntervalId::new();
        set_routine_test_presence(&fixture.runtime, PresenceMode::Away, interval).await;
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();

        let reopened = reopen(&fixture).await;
        let mut admitted = hull_runtime::testing::run_starts(&reopened);
        let mut changes = reopened.subscribe_changes();
        let (stop, consumer) = start_consumer(&fixture, &reopened);
        reopened.start_routine_scheduler().unwrap();
        let run = next_target_run(&mut admitted, &fixture).await;
        assert_eq!(
            wait_for_terminal_run(&mut changes, run.run).await,
            RunState::Completed
        );
        let task = reopened.run_record(run.project, run.run).await.unwrap().unwrap().context.task().unwrap();
        assert_routine_result_and_briefing(&reopened, fixture.project, task, interval).await;
        let saved = reopened
            .routine(fixture.project, routine)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(saved.last_run, Some(last) if last.task == task && last.state == RoutineLastRunState::Ok));
        assert!(saved.definition.next_due.unwrap().resolved_at.unwrap() > Timestamp::now());
        assert_eq!(fixture.provider.request_count(), 4);
        stop.send(()).unwrap();
        consumer.await.unwrap();
        reopened.shutdown(ShutdownMode::Drain).await.unwrap();

        assert_restart_scans_without_a_second_catch_up(&fixture, routine, run.run, task, interval)
            .await;
    });
}

async fn make_overdue(fixture: &RoutineProofFixture, routine: RoutineId, monthly: bool) {
    let item = fixture
        .runtime
        .routine(fixture.project, routine)
        .await
        .unwrap()
        .unwrap();
    let mut definition = item.definition;
    let expected_revision = definition.revision;
    definition.revision = expected_revision.next().unwrap();
    let now = Timestamp::now();
    let recent = now.as_utc() - jiff::SignedDuration::from_mins(1);
    let old =
        Timestamp::from_utc(now.as_utc() - jiff::SignedDuration::from_hours(131 * 24)).unwrap();
    let local = recent.to_zoned(jiff::tz::TimeZone::UTC);
    let at_local = local.time();
    let zone = ValidatedZone::parse("UTC").unwrap();
    definition.recurrence = if monthly {
        Recurrence::Monthly {
            day_of_month: local.date().day().try_into().unwrap(),
            at_local,
            zone,
        }
    } else {
        Recurrence::Daily { at_local, zone }
    };
    fixture
        .runtime
        .edit_routine(EditRoutineInput {
            routine,
            expected_revision,
            scheduled_at: old,
            definition,
        })
        .await
        .unwrap();
    let stored = fixture
        .runtime
        .routine(fixture.project, routine)
        .await
        .unwrap()
        .unwrap();
    let first = stored.definition.next_due.unwrap().resolved_at.unwrap();
    let minimum_days_overdue = if monthly { 60 } else { 128 };
    assert!(
        first.as_utc() < now.as_utc() - jiff::SignedDuration::from_hours(minimum_days_overdue * 24)
    );
}

async fn reopen(fixture: &RoutineProofFixture) -> Runtime {
    let runtime = runtime_with_routine_tool(
        fixture._directory.path(),
        fixture.project,
        fixture.route.clone(),
        fixture.provider.clone(),
    )
    .await;
    runtime
        .set_initial_host_provider_route_settings(route_settings(fixture.route.clone()))
        .unwrap();
    runtime.pin_project_roots().await.unwrap();
    runtime
}

fn start_consumer(
    fixture: &RoutineProofFixture,
    runtime: &Runtime,
) -> (
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let data = RuntimeHostData::for_test(
        runtime.clone(),
        fixture.executor.handle().clone(),
        fixture.project,
        route_settings(fixture.route.clone()),
    );
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let consumer = tokio::spawn(super::super::super::wake_consumer::run(
        data.project_contexts.clone(),
        runtime.clone(),
        Some(fixture.route.clone()),
        stopped,
    ));
    (stop, consumer)
}

async fn next_target_run(
    admitted: &mut hull_runtime::testing::RunStarts,
    fixture: &RoutineProofFixture,
) -> RunChange {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let event = admitted.recv().await.unwrap();
            if event.project == Some(fixture.project) && event.owner == fixture.target {
                break event;
            }
        }
    })
    .await
    .expect("scheduler should dispatch the target run")
}

async fn assert_restart_scans_without_a_second_catch_up(
    fixture: &RoutineProofFixture,
    routine: RoutineId,
    original_run: RunId,
    original_task: hull_core::TaskId,
    interval: AwayIntervalId,
) {
    let reopened = reopen(fixture).await;
    // The independent one-off proves the restarted scheduler and wake consumer both ran.
    let barrier = create_barrier_routine(&reopened, fixture, routine).await;
    let mut admitted = hull_runtime::testing::run_starts(&reopened);
    let mut changes = reopened.subscribe_changes();
    let (stop, consumer) = start_consumer(fixture, &reopened);
    reopened.start_routine_scheduler().unwrap();
    let barrier_run = next_target_run(&mut admitted, fixture).await;
    assert_ne!(barrier_run.run, original_run);
    assert_eq!(
        wait_for_terminal_run(&mut changes, barrier_run.run).await,
        RunState::Completed
    );
    let barrier_record = reopened
        .routine(fixture.project, barrier)
        .await
        .unwrap()
        .unwrap();
    let barrier_task = reopened
        .run_record(barrier_run.project, barrier_run.run)
        .await
        .unwrap()
        .unwrap()
        .context
        .task();
    assert!(
        matches!(barrier_record.last_run, Some(last) if Some(last.task) == barrier_task && last.state == RoutineLastRunState::Ok)
    );
    stop.send(()).unwrap();
    consumer.await.unwrap();
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    // Reopening checks the original durable result, future due time, and absence of owed wakes.
    assert_routine_result_after_reopen(fixture, routine, original_task, interval).await;
    assert_eq!(
        fixture.provider.request_count(),
        5,
        "restart must not dispatch the daily occurrence again"
    );
}

async fn create_barrier_routine(
    runtime: &Runtime,
    fixture: &RoutineProofFixture,
    daily: RoutineId,
) -> RoutineId {
    let mut definition = runtime
        .routine(fixture.project, daily)
        .await
        .unwrap()
        .unwrap()
        .definition;
    let now = Timestamp::now();
    let barrier = RoutineId::new();
    definition.id = barrier;
    definition.revision = RoutineRevision::FIRST;
    definition.recurrence = Recurrence::OneOff { at: now };
    definition.next_due = None;
    runtime
        .create_routine(CreateRoutineInput {
            scheduled_at: now,
            definition,
        })
        .await
        .unwrap();
    barrier
}
