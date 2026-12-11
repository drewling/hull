use std::{sync::Arc, time::Duration};

use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState, Scope, SeatId,
    SeatModelRoute, TaskId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, RunHandle, Runtime, SeatMessageExecution,
    ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use tokio::sync::Notify;

const WAIT: Duration = Duration::from_secs(10);

async fn send(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    route: &str,
    text: &str,
) -> (RunId, RunHandle) {
    let (run, task) = (RunId::new(), TaskId::new());
    runtime
        .create_task(project, task, text.into(), seat)
        .await
        .unwrap();
    let handle = runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text { text: text.into() }],
                ),
                execution: SeatMessageExecution {
                    run,
                    work: Some((Scope::of_project(project), task)),
                    route: RouteId::from(route),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    (run, handle)
}

async fn open_runtime(
    root: &std::path::Path,
    project: ProjectId,
    providers: &[(&str, Arc<ScriptedProvider>)],
) -> Runtime {
    Runtime::open_with_tools(
        root,
        providers
            .iter()
            .map(|(id, _)| {
                Route::new(
                    RouteId::from(*id),
                    ProviderId::from(*id),
                    "https://example.invalid",
                    "scripted",
                    None,
                )
            })
            .collect(),
        providers
            .iter()
            .map(|(id, adapter)| ProviderRegistration {
                id: ProviderId::from(*id),
                name: (*id).into(),
                adapter: adapter.clone(),
            })
            .collect(),
        vec![ToolRegistration::project_send_message(project)],
        None,
    )
    .await
    .unwrap()
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One journey: two busy seats with waiting messages and an unrelated active project."
)]
async fn stopping_a_team_cancels_its_runs_and_drops_every_waiting_message() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let worker = SeatId::new();
    let other_project = ProjectId::new();
    let other_seat = SeatId::new();
    let (lead_started, worker_started) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    // Each seat holds its turn until cancelled. The worker first messages the lead, so the lead
    // has a saved message waiting as well as one from the user.
    let first_release = Arc::new(Notify::new());
    let lead_provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("planned"), text_turn("leading")])
            .with_gate(lead_started.clone(), first_release.clone()),
    );
    let worker_provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "ask-lead",
                "send_message",
                serde_json::json!({"to":"Lead", "text":"Please review my branch"}),
            ),
            text_turn("working"),
        ])
        .with_gate_at_call(1, worker_started.clone(), Arc::new(Notify::new())),
    );
    let other_started = Arc::new(Notify::new());
    let other_release = Arc::new(Notify::new());
    let other_provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("uninterrupted")])
            .with_gate(other_started.clone(), other_release.clone()),
    );
    let mut providers = [
        ("team-lead", lead_provider.clone()),
        ("team-worker", worker_provider.clone()),
        ("other-project", other_provider.clone()),
    ];
    let runtime = open_runtime(root.path(), project, &providers).await;
    runtime
        .create_project(project, "Team".into(), root.path().into())
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    for (seat, route) in [(lead, "team-lead"), (worker, "team-worker")] {
        runtime
            .request_seat_model_change(project, seat, SeatModelRoute::new(route).unwrap())
            .await
            .unwrap();
    }

    let (_, first_handle) = send(&runtime, project, lead, "team-lead", "Plan").await;
    tokio::time::timeout(WAIT, lead_started.notified())
        .await
        .unwrap();
    let (lead_run, lead_handle) = send(&runtime, project, lead, "team-lead", "Review").await;
    first_release.notify_one();
    first_handle.wait_for_completion().await.unwrap();
    tokio::time::timeout(WAIT, lead_started.notified())
        .await
        .unwrap();
    let (worker_run, worker_handle) = send(&runtime, project, worker, "team-worker", "Build").await;
    tokio::time::timeout(WAIT, worker_started.notified())
        .await
        .unwrap();
    let (lead_next, lead_next_handle) =
        send(&runtime, project, lead, "team-lead", "Then this").await;
    let (worker_next, worker_next_handle) =
        send(&runtime, project, worker, "team-worker", "And this").await;

    let planned_task = TaskId::new();
    runtime
        .create_task(project, planned_task, "Later".into(), worker)
        .await
        .unwrap();

    let other_root = root.path().join("other");
    std::fs::create_dir(&other_root).unwrap();
    runtime
        .create_project(other_project, "Other project".into(), other_root)
        .await
        .unwrap();
    runtime
        .create_seat(
            other_project,
            other_seat,
            "Other seat".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    let (other_run, other_handle) = send(
        &runtime,
        other_project,
        other_seat,
        "other-project",
        "Continue",
    )
    .await;
    tokio::time::timeout(WAIT, other_started.notified())
        .await
        .unwrap();
    assert_eq!(
        runtime.projects_with_running_seats().await.unwrap(),
        [project, other_project].into()
    );

    tokio::time::timeout(WAIT, runtime.stop_project(project))
        .await
        .unwrap()
        .unwrap();

    for handle in [
        lead_handle,
        worker_handle,
        lead_next_handle,
        worker_next_handle,
    ] {
        assert!(handle.wait_for_completion().await.is_err());
    }
    for seat in [lead, worker] {
        assert_eq!(
            runtime.active_seat_run(Some(project), seat).await.unwrap(),
            None
        );
    }
    assert_eq!(
        runtime
            .active_seat_run(Some(other_project), other_seat)
            .await
            .unwrap()
            .map(|admitted| admitted.run),
        Some(other_run)
    );
    assert_eq!(
        runtime.projects_with_running_seats().await.unwrap(),
        [other_project].into()
    );
    other_release.notify_one();
    tokio::time::timeout(WAIT, other_handle.wait_for_completion())
        .await
        .unwrap()
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    // Nothing started after the stop, including the saved message from the worker to the lead.
    assert_eq!(lead_provider.request_count(), 2);
    assert_eq!(worker_provider.request_count(), 2);
    let store = hull_store::Store::open(root.path().join("hull.sqlite")).unwrap();
    for run in [lead_run, worker_run] {
        let record = store.run_record(Some(project), run).unwrap();
        assert_eq!(record.map(|record| record.state), Some(RunState::Cancelled));
    }
    for run in [lead_next, worker_next] {
        assert_eq!(store.run_record(Some(project), run).unwrap(), None);
    }
    // The worker's saved message to the lead would otherwise be delivered after a relaunch.
    assert_eq!(store.pending_messages(Some(project)).unwrap(), Vec::new());
    // Stopped and dropped work is cancelled rather than left waiting to start.
    let remaining = store.project_active_work(project).unwrap().items;
    assert!(remaining.iter().any(|item| item.task == planned_task));
    assert!(
        remaining
            .iter()
            .all(|item| item.task == planned_task || item.title == "Plan")
    );
    drop(store);

    let recovery_provider = Arc::new(ScriptedProvider::new(vec![text_turn("Recovered")]));
    providers[0].1 = recovery_provider.clone();
    let reopened = open_runtime(root.path(), project, &providers).await;
    assert!(
        reopened
            .projects_with_running_seats()
            .await
            .unwrap()
            .is_empty()
    );
    let (resumed_run, resumed_handle) = send(
        &reopened,
        project,
        lead,
        "team-lead",
        "New work after reopening",
    )
    .await;
    tokio::time::timeout(WAIT, resumed_handle.wait_for_completion())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        reopened
            .run_record(Some(project), resumed_run)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed,
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    recovery_provider.requests(|requests| {
        assert_eq!(requests.len(), 1);
        let messages = format!("{:?}", requests[0].messages);
        assert!(messages.contains("New work after reopening"), "{messages}");
        for stopped_message in ["Please review my branch", "Then this", "And this"] {
            assert!(!messages.contains(stopped_message), "{messages}");
        }
    });
    assert_eq!(worker_provider.request_count(), 2);
}

#[tokio::test]
async fn deleting_a_project_stops_its_work_and_removes_it_for_good_but_keeps_the_folder() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("kept");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("notes.txt"), "mine").unwrap();
    let (project, other) = (ProjectId::new(), ProjectId::new());
    let started = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("working")])
            .with_gate(started.clone(), Arc::new(Notify::new())),
    );
    let runtime = Runtime::open_with_tools(
        root.path(),
        vec![Route::new(
            RouteId::from("doomed"),
            ProviderId::from("doomed"),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("doomed"),
            name: "doomed".into(),
            adapter: provider,
        }],
        vec![],
        None,
    )
    .await
    .unwrap();
    runtime
        .create_project(project, "Doomed".into(), folder.clone())
        .await
        .unwrap();
    runtime
        .create_project(other, "Survivor".into(), root.path().into())
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    runtime
        .request_seat_model_change(project, lead, SeatModelRoute::new("doomed").unwrap())
        .await
        .unwrap();
    let (run, handle) = send(&runtime, project, lead, "doomed", "Work").await;
    tokio::time::timeout(WAIT, started.notified())
        .await
        .unwrap();

    tokio::time::timeout(WAIT, runtime.delete_project(project))
        .await
        .unwrap()
        .unwrap();

    assert!(handle.wait_for_completion().await.is_err());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let store = hull_store::Store::open(root.path().join("hull.sqlite")).unwrap();
    assert_eq!(store.run_record(Some(project), run).unwrap(), None);
    assert_eq!(store.pending_messages(Some(project)).unwrap(), Vec::new());
    let remaining = store.list_projects(0, 10).unwrap();
    let names: Vec<_> = remaining.projects.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Survivor"]);
    assert_eq!(std::fs::read(folder.join("notes.txt")).unwrap(), b"mine");
}
