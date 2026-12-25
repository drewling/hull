//! The runtime scheduler is the desktop app's only wake dispatcher.
use crate::runtime_data::bootstrap::test_support::scripted_host_runtime;
use hull_core::{
    CreateWorkInput, Message, ProjectId, Role, RunState, Scope, SeatId, TaskId, Timestamp, WakeId,
};
use hull_runtime::{
    HostProviderRouteSettings, ProjectRecoveryIssue, ProjectRootRecoveryOutcome,
    ProjectRuntimeContexts, ProviderError, RouteId, Runtime, RuntimeChange,
    testing::{ScriptedProvider, answered_host_wake, run_starts, scripted_question, text_turn},
};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::Notify;

async fn wait_until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("condition was not reached");
}

fn host_route_settings() -> HostProviderRouteSettings {
    HostProviderRouteSettings {
        default_route: Some(RouteId::from("host-wake-test")),
        ..Default::default()
    }
}

/// Creates a project with one owned task and a pending project wake for it.
async fn seed_project_wake(
    runtime: &Runtime,
    data: &Path,
    project_root: &Path,
) -> (ProjectId, WakeId) {
    let (project, seat, task, wake) = (
        ProjectId::new(),
        SeatId::new(),
        TaskId::new(),
        WakeId::new(),
    );
    runtime
        .create_project(project, "Test".into(), project_root.to_owned())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_work(CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "Work".into(),
            outcome: "Done".into(),
            done_condition: Some("Done".into()),
            owner: seat,
            input: vec![Message::from_text(Role::User, "project work")],
        })
        .await
        .unwrap();
    let sql = format!(
        "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state) VALUES('{wake}','{project}','{task}','{seat}','pending')"
    );
    assert!(
        std::process::Command::new("sqlite3")
            .arg(data.join("hull.sqlite"))
            .arg(sql)
            .status()
            .unwrap()
            .success()
    );
    (project, wake)
}

async fn pending_project_wakes(runtime: &Runtime, project: ProjectId) -> usize {
    runtime
        .pending_wakes_due(project, Timestamp::now(), 10)
        .await
        .unwrap()
        .len()
}

async fn wait_until_no_pending(runtime: &Runtime, project: ProjectId) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while pending_project_wakes(runtime, project).await != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the wake was claimed");
}

#[tokio::test]
async fn due_wake_in_an_unopened_project_starts_once() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("done")]));
    let runtime = scripted_host_runtime(root.path(), provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(host_route_settings())
        .unwrap();
    let (project, _) = seed_project_wake(&runtime, root.path(), &project_root).await;
    runtime.pin_project_roots().await.unwrap();
    let contexts = Arc::new(ProjectRuntimeContexts::new(
        Some(root.path().to_owned()),
        runtime.clone(),
    ));
    assert!(!contexts.is_open(project));

    runtime.start_routine_scheduler(Some(&contexts)).unwrap();
    wait_until(|| provider.request_count() == 1).await;

    assert!(contexts.is_open(project));
    wait_until_no_pending(&runtime, project).await;
    contexts
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    assert_eq!(provider.request_count(), 1, "the wake starts only once");
}

#[tokio::test]
async fn contextful_start_upgrades_an_existing_contextless_scheduler() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("done")]));
    let runtime = scripted_host_runtime(root.path(), provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(host_route_settings())
        .unwrap();
    let (project, _) = seed_project_wake(&runtime, root.path(), &project_root).await;
    runtime.pin_project_roots().await.unwrap();
    let contexts = Arc::new(ProjectRuntimeContexts::new(
        Some(root.path().to_owned()),
        runtime.clone(),
    ));

    // A host shell completion can start the scheduler before the app restores projects.
    runtime.start_routine_scheduler(None).unwrap();
    assert_eq!(provider.request_count(), 0);
    assert_eq!(pending_project_wakes(&runtime, project).await, 1);

    runtime.start_routine_scheduler(Some(&contexts)).unwrap();
    wait_until(|| provider.request_count() == 1).await;

    assert!(contexts.is_open(project));
    wait_until_no_pending(&runtime, project).await;
    contexts
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    assert_eq!(provider.request_count(), 1, "the wake starts only once");
}

#[tokio::test]
async fn project_with_a_moved_folder_stays_paused_until_recovered() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("done")]));
    let runtime = scripted_host_runtime(root.path(), provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(host_route_settings())
        .unwrap();
    let (project, _) = seed_project_wake(&runtime, root.path(), &project_root).await;
    runtime.pin_project_roots().await.unwrap();
    let moved_root = root.path().join("moved");
    std::fs::rename(&project_root, &moved_root).unwrap();
    let contexts = Arc::new(ProjectRuntimeContexts::new(
        Some(root.path().to_owned()),
        runtime.clone(),
    ));

    runtime.start_routine_scheduler(Some(&contexts)).unwrap();
    let mut recovery = None;
    for _ in 0..500 {
        recovery = contexts.recovery_issue(project).await;
        if recovery.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(recovery, Some(ProjectRecoveryIssue::MissingRoot));
    assert_eq!(provider.request_count(), 0);
    assert_eq!(pending_project_wakes(&runtime, project).await, 1);

    std::fs::rename(&moved_root, &project_root).unwrap();
    assert_eq!(pending_project_wakes(&runtime, project).await, 1);
    assert_eq!(
        provider.request_count(),
        0,
        "restoring the folder alone does not resume work"
    );
    assert!(matches!(
        contexts.retry_project_root_recovery(project).await,
        ProjectRootRecoveryOutcome::Recovered
    ));
    wait_until(|| provider.request_count() == 1).await;
    wait_until_no_pending(&runtime, project).await;
    contexts
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    assert_eq!(provider.request_count(), 1);
}

#[tokio::test]
async fn held_runs_do_not_block_other_wakes_and_quitting_drains_them() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            scripted_question(),
            text_turn("host"),
            text_turn("project"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let runtime = scripted_host_runtime(root.path(), provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(host_route_settings())
        .unwrap();
    let asking = runtime.clone();
    let ask = tokio::spawn(async move { answered_host_wake(&asking).await });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    release.notify_one();
    ask.await.unwrap().unwrap();
    let (project, _) = seed_project_wake(&runtime, root.path(), &project_root).await;
    runtime.pin_project_roots().await.unwrap();
    let contexts = Arc::new(ProjectRuntimeContexts::new(
        Some(root.path().to_owned()),
        runtime.clone(),
    ));
    let mut admitted = run_starts(&runtime);
    let mut changes = runtime.subscribe_changes();

    runtime.start_routine_scheduler(Some(&contexts)).unwrap();
    wait_until(|| provider.request_count() == 3).await;
    let project_run = loop {
        let event = admitted.try_recv().expect("both wake runs were admitted");
        if event.project == Some(project) {
            break event.run;
        }
    };

    let quitting = {
        let contexts = contexts.clone();
        tokio::spawn(async move { contexts.shutdown(hull_runtime::ShutdownMode::Drain).await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!quitting.is_finished(), "quitting must drain the held runs");
    release.notify_waiters();
    tokio::time::timeout(Duration::from_secs(5), quitting)
        .await
        .expect("quitting drains both runs")
        .unwrap()
        .unwrap();
    let mut completed = false;
    while let Ok(change) = changes.try_recv() {
        completed |= matches!(
            change,
            RuntimeChange::Run(run) if run.run == project_run && run.state == Some(RunState::Completed)
        );
    }
    assert!(completed, "quitting lets the admitted project run complete");
    assert_eq!(
        provider.request_count(),
        3,
        "quitting does not replay either wake"
    );
}

#[tokio::test]
async fn provider_failure_after_admission_does_not_redispatch_a_host_wake() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        scripted_question(),
        vec![Err(ProviderError::InvalidRequest)],
    ]));
    let runtime = scripted_host_runtime(root.path(), provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(host_route_settings())
        .unwrap();
    answered_host_wake(&runtime).await.unwrap();
    let mut admitted = run_starts(&runtime);

    runtime.start_routine_scheduler(None).unwrap();
    let run = tokio::time::timeout(Duration::from_secs(10), admitted.recv())
        .await
        .expect("the host wake starts")
        .unwrap()
        .run;
    wait_until(|| provider.request_count() == 2).await;
    loop {
        let state = runtime
            .run_record(None, run)
            .await
            .unwrap()
            .map(|run| run.state);
        if state == Some(RunState::Failed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let later = Timestamp::from_utc(jiff::Timestamp::MAX).unwrap();
    assert!(
        runtime
            .pending_host_wakes_due_page(later, None, 10)
            .await
            .unwrap()
            .wakes
            .is_empty()
    );
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    assert_eq!(provider.request_count(), 2);
}
