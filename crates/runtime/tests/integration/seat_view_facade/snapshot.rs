use super::*;

#[test]
fn admitted_active_work_read_finishes_its_seat_snapshot_during_shutdown() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(async {
            let directory = TempDir::new().unwrap();
            let runtime = make_runtime(&directory, &directory.path().join("hull.sqlite3"));
            let project = ProjectId::new();
            create_project_and_seat(&runtime, project, SeatId::new()).await;
            let (started, started_rx) = std::sync::mpsc::channel();
            let (release, release_rx) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                started.send(()).unwrap();
                release_rx.recv().unwrap();
            });
            started_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let snapshot = runtime.project_active_work_snapshot(project);
            tokio::pin!(snapshot);
            assert!(futures_util::poll!(snapshot.as_mut()).is_pending());
            let shutdown = runtime.shutdown(ShutdownMode::Drain);
            tokio::pin!(shutdown);
            assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
            assert!(matches!(
                runtime.seat_view_snapshot(project, 10).await,
                Err(hull_runtime::RuntimeError::ShuttingDown)
            ));
            release.send(()).unwrap();
            let result = tokio::time::timeout(std::time::Duration::from_secs(5), snapshot)
                .await
                .unwrap()
                .unwrap();
            assert!(
                result.seat_snapshot.is_ok(),
                "admitted read must finish its seat snapshot"
            );
            blocker.await.unwrap();
            shutdown.await.unwrap();
        });
}

#[tokio::test]
async fn persisted_running_without_a_runtime_execution_is_not_observed_active() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    store
        .create_project(CommandId::new(), project, "Scratch", directory.path())
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Builder", "worker")
        .unwrap();
    store
        .create_task(CommandId::new(), project, task, "Work", seat)
        .unwrap();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "route".into(),
            model: "fixture".into(),
        })
        .unwrap();
    // Constructing Runtime over the already-open Store does not start or register this run.
    let runtime = Runtime::new(store, directory.path().join("artifacts"), vec![], vec![]).unwrap();
    let snapshot = runtime.project_active_work_snapshot(project).await.unwrap();
    let item = snapshot
        .items
        .iter()
        .find(|item| item.task == task)
        .unwrap();
    assert_eq!(item.recorded_running_seat_ids, Ok(vec![seat]));
    assert_eq!(
        item.observed_active_seat_ids,
        Err(hull_core::ViewError::Unknown)
    );
    assert_eq!(
        item.observed_active_seat_ids_coverage,
        Err(hull_core::ViewError::Unknown)
    );
    let view = runtime.seat_view_snapshot(project, 500).await.unwrap();
    let supplied = runtime
        .project_active_work_snapshot_with_seat_view(project, &view)
        .await
        .unwrap();
    let item = supplied
        .items
        .iter()
        .find(|item| item.task == task)
        .unwrap();
    assert_eq!(item.recorded_running_seat_ids, Ok(vec![seat]));
    assert_eq!(
        item.observed_active_seat_ids,
        Err(hull_core::ViewError::Unknown)
    );
    assert_eq!(
        item.observed_active_seat_ids_coverage,
        Err(hull_core::ViewError::Unknown)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn live_generation_is_observed_and_clears_after_completion() {
    let directory = TempDir::new().unwrap();
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let (runtime, route) = gated_runtime(&directory, started.clone(), release.clone());
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let pending = TaskId::new();
    setup_observation_work(&runtime, &directory, (project, seat, task, pending)).await;
    let generation = spawn_observed_generation(runtime.clone(), project, seat, (task, run), route);
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    assert_live_observation(&runtime, project, seat, task, pending).await;
    release.notify_one();
    generation.await.unwrap().unwrap();
    let finished = runtime.project_active_work_snapshot(project).await.unwrap();
    let item = finished
        .items
        .iter()
        .find(|item| item.task == pending)
        .unwrap();
    assert_eq!(item.observed_active_seat_ids, Ok(Vec::new()));
    assert_eq!(item.recorded_running_seat_ids, Ok(Vec::new()));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancelled_generation_is_not_reported_as_active() {
    let directory = TempDir::new().unwrap();
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let (runtime, route) = gated_runtime(&directory, started.clone(), release);
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let pending = TaskId::new();
    setup_observation_work(&runtime, &directory, (project, seat, task, pending)).await;
    let generation = spawn_observed_generation(runtime.clone(), project, seat, (task, run), route);
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    runtime.cancel(run).await.unwrap();
    assert!(generation.await.unwrap().is_err());
    let snapshot = runtime.project_active_work_snapshot(project).await.unwrap();
    let item = snapshot
        .items
        .iter()
        .find(|item| item.task == pending)
        .unwrap();
    assert_eq!(item.observed_active_seat_ids, Ok(Vec::new()));
    assert_eq!(item.recorded_running_seat_ids, Ok(Vec::new()));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn spawn_observed_generation(
    runtime: Runtime,
    project: ProjectId,
    seat: SeatId,
    (task, run): (TaskId, RunId),
    route: hull_providers::RouteId,
) -> tokio::task::JoinHandle<Result<(), hull_runtime::RuntimeError>> {
    tokio::spawn(async move {
        runtime
            .generate(
                CommandId::new(),
                seat,
                hull_runtime::SeatMessageExecution {
                    run,
                    work: Some((hull_core::Scope::new(project, None, None).unwrap(), task)),
                    route,
                    max_output_tokens: Some(64),
                },
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Work".into(),
                    }],
                )],
                None,
            )
            .await
    })
}

async fn assert_live_observation(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    pending: TaskId,
) {
    let direct = runtime.project_active_work_snapshot(project).await.unwrap();
    let direct_item = direct.items.iter().find(|item| item.task == task).unwrap();
    assert_eq!(direct_item.observed_active_seat_ids, Ok(vec![seat]));
    assert_eq!(direct_item.observed_active_seat_ids_coverage, Ok(()));
    let view = runtime.seat_view_snapshot(project, 500).await.unwrap();
    let active = runtime
        .project_active_work_snapshot_with_seat_view(project, &view)
        .await
        .unwrap();
    let item = active.items.iter().find(|item| item.task == task).unwrap();
    assert_eq!(item.observed_active_seat_ids, Ok(vec![seat]));
    assert_eq!(item.observed_active_seat_ids_coverage, Ok(()));
    assert_eq!(item.recorded_running_seat_ids, Ok(vec![seat]));
    assert_partial_observation(runtime, project, seat, task, &view).await;
    assert_stale_observation(runtime, project, seat, task, &view).await;
    let mut inconsistent = view.clone();
    inconsistent
        .seats
        .iter_mut()
        .find(|entry| entry.seat == seat)
        .unwrap()
        .current_task
        .as_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .id = pending;
    let snapshot = runtime
        .project_active_work_snapshot_with_seat_view(project, &inconsistent)
        .await
        .unwrap();
    let item = snapshot
        .items
        .iter()
        .find(|item| item.task == pending)
        .unwrap();
    assert_eq!(
        item.observed_active_seat_ids,
        Err(hull_core::ViewError::Unknown)
    );
    assert_eq!(
        item.observed_active_seat_ids_coverage,
        Err(hull_core::ViewError::Unknown)
    );
}

async fn assert_partial_observation(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    view: &hull_core::SeatViewSnapshot,
) {
    let mut partial = view.clone();
    let mut unavailable = partial.seats.first().unwrap().clone();
    unavailable.seat = SeatId::new();
    unavailable.current_task = Err(hull_core::ViewError::Unavailable);
    unavailable.current_run = Err(hull_core::ViewError::Unavailable);
    partial.seats.push(unavailable);
    let partial = runtime
        .project_active_work_snapshot_with_seat_view(project, &partial)
        .await
        .unwrap();
    let item = partial.items.iter().find(|item| item.task == task).unwrap();
    assert_eq!(item.observed_active_seat_ids, Ok(vec![seat]));
    assert_eq!(
        item.observed_active_seat_ids_coverage,
        Err(hull_core::ViewError::Unavailable)
    );
    assert_eq!(item.recorded_running_seat_ids, Ok(vec![seat]));
    assert_eq!(
        item.recorded_running_seat_ids_coverage,
        Err(hull_core::ViewError::Unavailable)
    );
}

async fn assert_stale_observation(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    view: &hull_core::SeatViewSnapshot,
) {
    let mut stale = view.clone();
    stale
        .seats
        .iter_mut()
        .find(|entry| entry.seat == seat)
        .unwrap()
        .current_run = Ok(None);
    let inconsistent = runtime
        .project_active_work_snapshot_with_seat_view(project, &stale)
        .await
        .unwrap();
    let item = inconsistent
        .items
        .iter()
        .find(|item| item.task == task)
        .unwrap();
    assert_eq!(
        item.observed_active_seat_ids,
        Err(hull_core::ViewError::Unknown)
    );
    assert_eq!(
        item.observed_active_seat_ids_coverage,
        Err(hull_core::ViewError::Unknown)
    );
}

fn gated_runtime(
    directory: &TempDir,
    started: std::sync::Arc<tokio::sync::Notify>,
    release: std::sync::Arc<tokio::sync::Notify>,
) -> (Runtime, hull_providers::RouteId) {
    let provider = std::sync::Arc::new(
        hull_runtime::testing::ScriptedProvider::new(vec![hull_runtime::testing::text_turn(
            "done",
        )])
        .with_gate(started, release),
    );
    let route = hull_providers::RouteId::from("route");
    let provider_id = hull_providers::ProviderId::from("provider");
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite3")).unwrap(),
        directory.path().join("artifacts"),
        vec![hull_providers::Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "model",
            None,
        )],
        vec![hull_runtime::ProviderRegistration {
            id: provider_id,
            name: "provider".into(),
            adapter: provider,
        }],
    )
    .unwrap();
    (runtime, route)
}

async fn setup_observation_work(
    runtime: &Runtime,
    directory: &TempDir,
    (project, seat, task, pending): (ProjectId, SeatId, TaskId, TaskId),
) {
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Scratch".into(),
            directory.path().into(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Builder".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    runtime
        .create_task(CommandId::new(), project, task, "Work".into(), seat)
        .await
        .unwrap();
    runtime
        .create_task(CommandId::new(), project, pending, "Pending".into(), seat)
        .await
        .unwrap();
}

#[tokio::test]
async fn runtime_seat_view_facade_reopens_without_waking() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();

    let runtime = make_runtime(&directory, &database);
    create_project_and_seat(&runtime, project, seat).await;

    let before = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(before.availability, Ok(()));
    assert_eq!(before.seats.len(), 1);
    assert_eq!(before.seats[0].seat, seat);
    assert_eq!(before.seats[0].execution, ExecutionState::Idle);
    assert!(matches!(
        runtime.seat_view_snapshot(project, 0).await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::LimitExceeded
        ))
    ));
    assert!(matches!(
        runtime.seat_view_snapshot(ProjectId::new(), 10).await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::ProjectNotFound
        ))
    ));

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = make_runtime(&directory, &database);
    let reopened_view = reopened.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(reopened_view.project, before.project);
    assert_eq!(reopened_view.seats[0].seat, before.seats[0].seat);
    assert_eq!(reopened_view.seats[0].execution, ExecutionState::Idle);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
