use super::*;
use hull_core::{RunId, TaskId};
use hull_runtime::testing::{ScriptedProvider, text_turn};
use hull_runtime::{ProviderId, ProviderRegistration, Route, RouteId};
use std::sync::Arc;
use tokio::sync::Notify;

fn gated_runtime(root: &std::path::Path) -> (Runtime, Arc<Notify>, Arc<Notify>) {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = ScriptedProvider::new(vec![text_turn("Finished")])
        .with_gate(started.clone(), release.clone());
    let runtime = Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![Route::new(
            RouteId::from("race-route"),
            ProviderId::from("race-provider"),
            "https://example.invalid",
            "fixture-model",
            None,
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("race-provider"),
            name: "race fixture".into(),
            adapter: Arc::new(provider),
        }],
    )
    .unwrap();
    (runtime, started, release)
}

fn start_run(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    target: (ProjectId, SeatId, TaskId, RunId),
) -> tokio::task::JoinHandle<Result<(), hull_runtime::RuntimeError>> {
    let (project, seat, task, run) = target;
    let runtime = runtime.clone();
    executor.spawn(async move {
        runtime
            .generate(
                CommandId::new(),
                seat,
                hull_runtime::SeatMessageExecution {
                    run,
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route: RouteId::from("race-route"),
                    max_output_tokens: Some(8),
                },
                Vec::new(),
                None,
            )
            .await
    })
}

fn project_with_work(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    root: &std::path::Path,
) -> (ProjectId, SeatId, TaskId, EventCursor) {
    let (project, _) = open_test_project(executor, runtime, root, "Run race");
    let seat = SeatId::new();
    let task = TaskId::new();
    executor
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            seat,
            "Worker".into(),
            "worker".into(),
        ))
        .unwrap();
    executor
        .block_on(runtime.create_task(CommandId::new(), project, task, "Work".into(), seat))
        .unwrap();
    (
        project,
        seat,
        task,
        latest_event_cursor(executor, runtime, project),
    )
}

fn assert_running(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    target: (ProjectId, SeatId, RunId),
) {
    let (project, seat, run) = target;
    let snapshot = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap();
    assert!(
        snapshot
            .seats
            .iter()
            .any(|item| item.seat == seat && item.current_run == Ok(Some(run)))
    );
}

fn finish_generation(
    executor: &tokio::runtime::Runtime,
    release: &Notify,
    generation: tokio::task::JoinHandle<Result<(), hull_runtime::RuntimeError>>,
) {
    release.notify_one();
    executor.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), generation)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    });
}

#[test]
fn project_change_drain_keeps_relevant_and_lagged_hints() {
    let project = ProjectId::new();
    let other = ProjectId::new();
    let (sender, mut receiver) = tokio::sync::broadcast::channel(4);
    sender
        .send(hull_runtime::RuntimeChange::Data {
            project: Some(other),
            decision: None,
        })
        .unwrap();
    sender
        .send(hull_runtime::RuntimeChange::Data {
            project: Some(project),
            decision: None,
        })
        .unwrap();
    assert_eq!(
        super::super::project_changed(&mut receiver, project),
        Ok(true)
    );
    sender
        .send(hull_runtime::RuntimeChange::Data {
            project: None,
            decision: None,
        })
        .unwrap();
    assert_eq!(
        super::super::project_changed(&mut receiver, project),
        Ok(true)
    );
    let (sender, mut receiver) = tokio::sync::broadcast::channel(1);
    sender
        .send(hull_runtime::RuntimeChange::Data {
            project: Some(other),
            decision: None,
        })
        .unwrap();
    sender
        .send(hull_runtime::RuntimeChange::Data {
            project: Some(other),
            decision: None,
        })
        .unwrap();
    assert_eq!(
        super::super::project_changed(&mut receiver, project),
        Ok(true)
    );
}

#[gpui::test]
async fn unrelated_project_changes_do_not_restart_a_mounted_home_read(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let other_root = root.path().join("other");
    std::fs::create_dir(&other_root).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, _, _) = gated_runtime(root.path());
    let (project, _, _, _) = project_with_work(&executor, &runtime, root.path());
    let (other, _) = open_test_project(&executor, &runtime, &other_root, "Other project");
    let data = runtime_data(runtime.clone(), &executor, project, "Run race");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let (mut read_started, release_read) = hold_request(project, RequestKind::Home);
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.destination = super::super::super::AppDestination::ProjectHome;
            shell.request_project_home_load(cx);
        })
    });
    receive_with_window(&mut read_started, window).await;
    let held = crate::runtime_data::test_support::occupy_read_slots(&data);
    executor
        .block_on(runtime.create_seat(
            CommandId::new(),
            other,
            SeatId::new(),
            "Other worker".into(),
            "worker".into(),
        ))
        .unwrap();
    release_read.send(()).unwrap();
    window
        .condition(&shell, |shell, _| shell.project_home_task.is_none())
        .await;
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(matches!(&shell.project_home.as_ref().unwrap().metadata, crate::project_home::ProjectHomeSection::Ready(project) if project.name == "Run race"));
    });
    drop(held);
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn home_rereads_old_snapshot_when_run_admits_at_same_cursor(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, provider_started, provider_release) = gated_runtime(root.path());
    let (project, seat, task, cursor) = project_with_work(&executor, &runtime, root.path());
    let data = runtime_data(runtime.clone(), &executor, project, "Run race");
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let (mut old_read, release_read) = hold_request(project, RequestKind::Home);
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.destination = super::super::super::AppDestination::ProjectHome;
            shell.request_project_home_load(cx);
        })
    });
    receive_with_window(&mut old_read, window).await;
    let run = RunId::new();
    let generation = start_run(&executor, &runtime, (project, seat, task, run));
    executor.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), provider_started.notified())
            .await
            .unwrap();
    });
    assert_eq!(latest_event_cursor(&executor, &runtime, project), cursor);
    assert_running(&executor, &runtime, (project, seat, run));
    release_read.send(()).unwrap();
    window
        .condition(&shell, |shell, _| shell.project_home_task.is_none())
        .await;
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(
            shell
                .snapshot
                .seats
                .iter()
                .any(|item| item.seat == seat && item.current_run == Ok(Some(run))),
            "home must not install the older idle snapshot"
        );
    });
    finish_generation(&executor, &provider_release, generation);
    window.update(|_, cx| shell.update(cx, |shell, _| shell.reset_project_event_consumer()));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
