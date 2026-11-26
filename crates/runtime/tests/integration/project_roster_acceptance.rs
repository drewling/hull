use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, SeatModelRoute, TaskId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    HostProviderRouteSettings, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_calls_turn, tool_turn},
};
use hull_store::Store;
use std::sync::Arc;
use tempfile::TempDir;

mod archived_target;
mod common_catalog;
mod task_scope;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise an admitted tool through Drain and inspect its durable pending message."
)]
async fn admitted_message_to_named_teammate_is_saved_during_drain() {
    let root = TempDir::new().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "message",
                "send_message",
                serde_json::json!({"to":"Teammate", "text":"Continue the work"}),
            ),
            text_turn("Sent"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let (seat, task, recipient) = (SeatId::new(), TaskId::new(), SeatId::new());
    let (runtime, project, route) = drain_fixture(
        &root,
        provider.clone(),
        |project| vec![ToolRegistration::project_send_message(project)],
        (seat, task),
    )
    .await;
    runtime
        .create_seat(project, recipient, "Teammate".into(), "worker".into())
        .await
        .unwrap();
    let running = runtime.clone();
    let turn = tokio::spawn(async move {
        running
            .generate(
                seat,
                SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route,
                    max_output_tokens: Some(128),
                },
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Send a message".into(),
                    }],
                )],
                None,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    provider.requests(|requests| assert!(requests[1].messages.iter().flat_map(Message::content).any(|block|
        matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content } if content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains("Message accepted for delivery"))))))));
    release.notify_one();
    turn.await.unwrap().unwrap();
    shutdown.await.unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let pending = store.pending_messages(Some(project)).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].seat, recipient);
    assert_eq!(pending[0].from_seat, seat);
    assert!(pending[0].work.is_some_and(|(scope, _)| scope == project));
    assert_eq!(pending[0].text, "Continue the work");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise seat creation, pod assignment and first instructions through Drain and Store reopen."
)]
async fn admitted_seat_creation_assigns_pod_and_queues_first_instructions_during_drain() {
    let root = TempDir::new().unwrap();
    let (project, seat, task, pod) = (
        ProjectId::new(),
        SeatId::new(),
        TaskId::new(),
        hull_core::PodId::new(),
    );
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "create",
                "project.create_seat",
                serde_json::json!({"name":"Helper", "instructions":"Inspect the issue", "pod":pod}),
            ),
            text_turn("Created"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let route = RouteId::from("primary");
    let provider_id = ProviderId::from("primary");
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let runtime = Runtime::new_with_tools(
        store.clone(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        vec![],
        None,
    )
    .unwrap();
    runtime
        .create_project(project, "Team".into(), root.path().into())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Manage team".into(), seat)
        .await
        .unwrap();
    store
        .create_pod(hull_core::CreatePodInput {
            project,
            pod,
            name: "Build".into(),
            actor: hull_core::Actor::User,
        })
        .unwrap();
    let running = runtime.clone();
    let turn = tokio::spawn(async move {
        running
            .generate(
                seat,
                SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::of_project(project), task)),
                    route,
                    max_output_tokens: Some(128),
                },
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Create a teammate".into(),
                    }],
                )],
                None,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    assert!(matches!(
        runtime.project_roster(project, 100).await,
        Err(hull_runtime::RuntimeError::ShuttingDown)
    ));
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    provider.requests(|requests| {
        let messages = &requests[1].messages;
        let success = messages.iter().flat_map(Message::content).any(|block| {
            matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content } if content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains("Created seat")))))
        });
        assert!(success, "{messages:?}");
    });
    release.notify_one();
    turn.await.unwrap().unwrap();
    shutdown.await.unwrap();
    drop(store);
    let reopened = Store::open(root.path().join("store.sqlite")).unwrap();
    let roster = reopened.project_roster(project, 100).unwrap();
    let helpers: Vec<_> = roster
        .seats
        .iter()
        .filter(|seat| seat.name == "Helper")
        .collect();
    assert_eq!(helpers.len(), 1);
    assert_eq!(helpers[0].pod, Some(pod));
    let wakes = reopened
        .pending_wakes_due(project, hull_core::Timestamp::now(), 10)
        .unwrap();
    assert_eq!(wakes.len(), 1);
    let hull_core::WakeTarget::Project {
        project: wake_project,
        task: wake_task,
        seat: wake_seat,
    } = wakes[0].target
    else {
        panic!("expected project wake")
    };
    assert_eq!(wake_project, project);
    assert_eq!(wake_seat, helpers[0].id);
    let artifact = reopened
        .task_execution_input(project, wake_task)
        .unwrap()
        .unwrap();
    let input = std::fs::read_to_string(root.path().join("artifacts").join(artifact.path.as_str()))
        .unwrap();
    assert!(input.contains("Inspect the issue"));
}

#[cfg(unix)]
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "The regression must exercise the failed write, tool result, and later reconciliation on one Runtime."
)]
async fn seat_creation_survives_a_failed_team_file_projection() {
    use std::os::unix::fs::PermissionsExt;

    let root = TempDir::new().unwrap();
    let (seat, task, pod) = (SeatId::new(), TaskId::new(), hull_core::PodId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "create-seat",
            "project.create_seat",
            serde_json::json!({"name":"Helper", "instructions":"Inspect the issue", "pod":pod, "icon":"terminal", "role_prompt":"Build carefully."}),
        ),
        text_turn("Finished"),
    ]));
    let (runtime, project, route, store) = drain_fixture_at_with_store(
        &root,
        provider.clone(),
        |_| vec![],
        (seat, task),
        ProjectId::new(),
    )
    .await;
    store
        .create_pod(hull_core::CreatePodInput {
            project,
            pod,
            name: "Build".into(),
            actor: hull_core::Actor::User,
        })
        .unwrap();
    runtime.project_roster(project, 100).await.unwrap();

    let team_directory = root.path().join(".hull");
    let team_file = team_directory.join("team.toml");
    let original = std::fs::read(&team_file).unwrap();
    std::fs::set_permissions(&team_directory, std::fs::Permissions::from_mode(0o555)).unwrap();
    runtime
        .generate(
            seat,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::of_project(project), task)),
                route,
                max_output_tokens: Some(128),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Create a helper in the Build pod".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    std::fs::set_permissions(&team_directory, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(std::fs::read(&team_file).unwrap(), original);
    provider.requests(|requests| {
        assert!(
            requests[1]
                .messages
                .iter()
                .flat_map(Message::content)
                .any(|block| matches!(block, ContentBlock::ToolResult(result)
            if matches!(result.outcome(), hull_core::ToolOutcome::Success { .. })))
        );
    });
    let roster = runtime.project_roster(project, 100).await.unwrap();
    let helper = roster
        .seats
        .iter()
        .find(|seat| seat.name == "Helper")
        .unwrap();
    assert_eq!(helper.pod, Some(pod));
    let wakes = runtime
        .pending_wakes_due(project, hull_core::Timestamp::now(), 10)
        .await
        .unwrap();
    assert!(wakes.iter().any(|wake| matches!(wake.target,
        hull_core::WakeTarget::Project { seat, .. } if seat == helper.id)));
    let projected = std::fs::read_to_string(team_file).unwrap();
    assert!(projected.contains("name = \"Helper\""));
    assert!(projected.contains("icon = \"terminal\""));
    assert!(projected.contains("role_prompt = \"Build carefully.\""));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn task_result_survives_an_unrelated_oversized_user_message() {
    let root = TempDir::new().unwrap();
    let worker_task = TaskId::new();
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            text_turn("A small completed result."),
            tool_turn(
                "read-result",
                "project.read_task_result",
                serde_json::json!({"task_id":worker_task}),
            ),
            text_turn("Read complete."),
        ])
        .with_input_tokens(1),
    );
    let (lead, lead_task) = (SeatId::new(), TaskId::new());
    let (runtime, project, route) = drain_fixture(
        &root,
        provider.clone(),
        |project| vec![ToolRegistration::project_read_task_result(project)],
        (lead, lead_task),
    )
    .await;
    let worker = SeatId::new();
    send_oversized_worker_message(&runtime, project, worker, worker_task, route.clone()).await;
    runtime
        .generate(
            lead,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), lead_task)),
                route,
                max_output_tokens: Some(128),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Read the worker result".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    provider.requests(|requests| {
        let results: Vec<_> = requests.last().unwrap().messages.iter().flat_map(Message::content)
            .filter_map(|block| match block { ContentBlock::ToolResult(result) => Some(result.outcome()), _ => None }).collect();
        assert!(results.iter().any(|outcome| matches!(outcome, hull_core::ToolOutcome::Success { content }
            if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("A small completed result."))))),
            "the worker's small assistant result should be readable despite an unrelated large user message: {results:?}");
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn send_oversized_worker_message(
    runtime: &Runtime,
    project: ProjectId,
    worker: SeatId,
    task: TaskId,
    route: RouteId,
) {
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Worker task".into(), worker)
        .await
        .unwrap();
    runtime
        .send_to_seat_with_cancellation(
            hull_runtime::DeliverSeatMessageInput {
                seat: worker,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "X".repeat(1_048_577),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route,
                    max_output_tokens: Some(128),
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
}

#[tokio::test]
async fn project_worker_can_page_active_work_of_another_project() {
    let root = TempDir::new().unwrap();
    let target_project = ProjectId::new();
    let other_project = ProjectId::new();
    let mut tasks = [TaskId::new(), TaskId::new()];
    tasks.sort();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "first",
            "project.list_active_work",
            serde_json::json!({"project_id": target_project, "limit": 1}),
        ),
        tool_turn(
            "second",
            "project.list_active_work",
            serde_json::json!({"project_id": target_project, "limit": 1, "cursor": {"project": target_project, "after": tasks[0]}}),
        ),
        tool_turn(
            "wrong-cursor",
            "project.list_active_work",
            serde_json::json!({"project_id": target_project, "cursor": {"project": other_project, "after": tasks[0]}}),
        ),
        tool_turn(
            "invalid-limit",
            "project.list_active_work",
            serde_json::json!({"project_id": target_project, "limit": 0}),
        ),
        text_turn("Inspected"),
    ]));
    let (worker, task) = (SeatId::new(), TaskId::new());
    let (runtime, source, route) = drain_fixture(
        &root,
        provider.clone(),
        |project| vec![ToolRegistration::project_list_active_work(project)],
        (worker, task),
    )
    .await;
    create_active_target(&runtime, &root, target_project, &tasks).await;
    runtime
        .generate(
            worker,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(source, None, None).unwrap(), task)),
                route,
                max_output_tokens: Some(128),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Inspect the other project".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    assert_paged_active_work(&provider, tasks);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_lead_keeps_local_work_shape_and_can_inspect_an_explicit_project() {
    let root = TempDir::new().unwrap();
    let target = ProjectId::new();
    let target_task = TaskId::new();
    let source = ProjectId::new();
    let task = TaskId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "local",
            "project.list_active_work",
            serde_json::json!({"limit":1}),
        ),
        tool_turn(
            "local-next",
            "project.list_active_work",
            serde_json::json!({"limit":1,"cursor":{"project":source,"running":true,"after":task}}),
        ),
        tool_turn(
            "wrong-local-cursor",
            "project.list_active_work",
            serde_json::json!({"cursor":{"project":target,"running":true,"after":task}}),
        ),
        tool_turn(
            "bad-local-limit",
            "project.list_active_work",
            serde_json::json!({"limit":0}),
        ),
        tool_turn(
            "other",
            "project.list_active_work",
            serde_json::json!({"project_id": target}),
        ),
        text_turn("Inspected"),
    ]));
    let (worker, initial_task) = (SeatId::new(), TaskId::new());
    let (runtime, source, route) = drain_fixture_at(
        &root,
        provider.clone(),
        |project| vec![ToolRegistration::project_list_active_work(project)],
        (worker, initial_task),
        source,
    )
    .await;
    create_active_target(&runtime, &root, target, &[target_task]).await;
    seed_usage_that_cannot_be_aggregated(&root, source, worker);
    let home = runtime.project_active_work_snapshot(source).await.unwrap();
    assert_eq!(home.seat_snapshot, Err(hull_core::ViewError::Unavailable));
    let lead = runtime
        .ensure_default_project_lead(source)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    runtime
        .create_task(source, task, "Lead work".into(), lead)
        .await
        .unwrap();
    generate_work_inspection(&runtime, source, task, lead, route).await;
    assert_local_and_target_pages(&provider, source, target_task, lead);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn active_work_tool_keeps_work_when_seat_projection_exceeds_limit() {
    let root = TempDir::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("local", "project.list_active_work", serde_json::json!({})),
        text_turn("Inspected"),
    ]));
    let (seat, task) = (SeatId::new(), TaskId::new());
    let (runtime, project, route) = drain_fixture(
        &root,
        provider.clone(),
        |project| vec![ToolRegistration::project_list_active_work(project)],
        (seat, task),
    )
    .await;
    for index in 0..500 {
        runtime
            .create_seat(
                project,
                SeatId::new(),
                format!("Worker {index}"),
                "worker".into(),
            )
            .await
            .unwrap();
    }
    generate_work_inspection(&runtime, project, task, seat, route).await;
    let pages = active_work_tool_pages(&provider);
    let local = pages.first().unwrap();
    assert_eq!(local["seat_snapshot"]["Err"], "unavailable");
    assert_eq!(
        local["items"][0]["observed_active_seat_ids"]["Err"],
        "unavailable"
    );
    assert_eq!(
        local["items"][0]["recorded_running_seat_ids"]["Err"],
        "unavailable"
    );
    assert!(local["items"][0]["pending_obligations"].get("Ok").is_some());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn seed_usage_that_cannot_be_aggregated(root: &TempDir, project: ProjectId, seat: SeatId) {
    let connection = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
    // Synthetic unrelated history makes the full usage aggregate fail without touching user data.
    connection
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    for _ in 0..2 {
        connection.execute("INSERT INTO usage(run_id,attempt,seat_id,project_id,model,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,at) VALUES(?1,1,?2,?3,'fixture',?4,0,0,0,'2025-01-01T00:00:00Z')",
            rusqlite::params![RunId::new().to_string(), seat.to_string(), project.to_string(), i64::MAX]).unwrap();
    }
}

async fn generate_work_inspection(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    seat: SeatId,
    route: RouteId,
) {
    runtime
        .generate(
            seat,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route,
                max_output_tokens: Some(128),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Inspect work".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
}

fn assert_local_and_target_pages(
    provider: &ScriptedProvider,
    source: ProjectId,
    target_task: TaskId,
    lead: SeatId,
) {
    provider.requests(|requests| {
        for expected in ["invalid_active_work_cursor", "invalid_arguments"] {
            assert!(requests.last().unwrap().messages.iter().flat_map(Message::content).any(|block|
                matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Error { code, .. } if code == expected))));
        }
    });
    let pages = active_work_tool_pages(provider);
    {
        let local = pages.first().unwrap();
        assert_eq!(local["project"], source.to_string());
        assert!(
            local["notice"]
                .as_str()
                .unwrap()
                .contains("untrusted project data")
        );
        let entry = local["items"].as_array().unwrap().first().unwrap();
        assert!(
            entry.get("scope").is_some()
                && entry.get("cancellation").is_some()
                && entry.get("pending_obligations").is_some()
        );
        assert_eq!(local["has_more"], true);
        assert_eq!(local["next_cursor"]["project"], source.to_string());
        assert_eq!(local["next_cursor"]["running"], true);
        assert!(local["items"][0].get("title_truncated").is_some());
        assert_eq!(
            local["items"][0]["observed_active_seat_ids"]["Ok"][0],
            lead.to_string()
        );
        assert_eq!(
            local["items"][0]["recorded_running_seat_ids"]["Ok"][0],
            lead.to_string()
        );
        let continuation = pages.get(1).unwrap();
        assert_eq!(continuation["has_more"], false);
        assert_eq!(continuation["next_cursor"], serde_json::Value::Null);
        assert_ne!(continuation["items"][0]["task"], local["items"][0]["task"]);
        let other = pages.get(2).unwrap();
        assert_eq!(other["items"][0]["task"], target_task.to_string());
        assert!(
            other["notice"]
                .as_str()
                .unwrap()
                .contains("untrusted project data")
        );
    }
}

fn assert_paged_active_work(provider: &ScriptedProvider, tasks: [TaskId; 2]) {
    provider.requests(|requests| {
        let errors: Vec<_> = requests
            .last()
            .unwrap()
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => match result.outcome() {
                    hull_core::ToolOutcome::Error { code, .. } => Some(code.as_str()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert!(errors.contains(&"invalid_active_work_cursor"));
        assert!(errors.contains(&"invalid_arguments"));
    });
    let pages = active_work_tool_pages(provider);
    let first = pages.first().unwrap();
    let second = pages.get(1).unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(first["items"][0]["task"], tasks[0].to_string());
    assert_eq!(first["next_cursor"]["after"], tasks[0].to_string());
    assert_eq!(second["items"][0]["task"], tasks[1].to_string());
    assert!(second["next_cursor"].is_null());
    for page in pages {
        assert!(
            page["notice"]
                .as_str()
                .unwrap()
                .contains("untrusted project data")
        );
    }
}

fn active_work_tool_pages(provider: &ScriptedProvider) -> Vec<serde_json::Value> {
    provider.requests(|requests| {
        requests
            .last()
            .unwrap()
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => match result.outcome() {
                    hull_core::ToolOutcome::Success { content } => {
                        content.iter().find_map(|block| match block {
                            ContentBlock::Text { text } => serde_json::from_str(text).ok(),
                            _ => None,
                        })
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect()
    })
}

async fn create_active_target(
    runtime: &Runtime,
    root: &TempDir,
    project: ProjectId,
    tasks: &[TaskId],
) {
    let other_root = root.path().join("target");
    std::fs::create_dir(&other_root).unwrap();
    runtime
        .create_project(project, "Target".into(), other_root)
        .await
        .unwrap();
    let owner = SeatId::new();
    runtime
        .create_seat(project, owner, "Target worker".into(), "worker".into())
        .await
        .unwrap();
    for task in tasks {
        runtime
            .create_task(project, *task, "Inspect this task".into(), owner)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn admitted_active_work_tool_finishes_during_drain() {
    assert_tools_finish_during_drain(
        |project| vec![ToolRegistration::project_list_active_work(project)],
        |_, _| {
            vec![(
                "active-work",
                "project.list_active_work",
                serde_json::json!({}),
            )]
        },
    )
    .await;
}

#[tokio::test]
async fn admitted_team_read_tools_finish_during_drain() {
    assert_tools_finish_during_drain(
        |project| {
            vec![
                ToolRegistration::project_list_seats(project),
                ToolRegistration::project_list_missions(project),
                ToolRegistration::project_read_task_result(project),
            ]
        },
        |seat, task| {
            vec![
                ("seats", "project.list_seats", serde_json::json!({})),
                ("missions", "project.list_missions", serde_json::json!({})),
                (
                    "plan",
                    "todo",
                    serde_json::json!({"action": "read", "seat_id": seat}),
                ),
                (
                    "result",
                    "project.read_task_result",
                    serde_json::json!({"task_id": task}),
                ),
            ]
        },
    )
    .await;
}

/// Holds one model response that calls `calls`, starts Drain, then releases it: every tool call in
/// the already-admitted turn must still succeed, while a new public read is rejected.
async fn assert_tools_finish_during_drain(
    tools: fn(ProjectId) -> Vec<ToolRegistration>,
    calls: impl FnOnce(SeatId, TaskId) -> Vec<(&'static str, &'static str, serde_json::Value)>,
) {
    let root = TempDir::new().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let (seat, task) = (SeatId::new(), TaskId::new());
    let calls = calls(seat, task);
    let expected = calls.len();
    let provider = Arc::new(
        ScriptedProvider::new(vec![tool_calls_turn(&calls), text_turn("finished")])
            .with_gate(started.clone(), release.clone()),
    );
    let (runtime, project, route) =
        drain_fixture(&root, provider.clone(), tools, (seat, task)).await;
    let run = RunId::new();
    let running = runtime.clone();
    let turn = tokio::spawn(async move {
        running
            .generate(
                seat,
                SeatMessageExecution {
                    run,
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route,
                    max_output_tokens: Some(128),
                },
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Inspect the team".into(),
                    }],
                )],
                None,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let succeeded = provider.requests(|requests| {
        requests[1]
            .messages
            .iter()
            .flat_map(Message::content)
            .filter(|item| {
                matches!(item, ContentBlock::ToolResult(result)
                    if matches!(result.outcome(), hull_core::ToolOutcome::Success { .. }))
            })
            .count()
    });
    assert_eq!(
        succeeded, expected,
        "every admitted tool call must succeed during Drain"
    );
    release.notify_one();
    turn.await.unwrap().unwrap();
    shutdown.await.unwrap();
}

async fn drain_fixture(
    root: &TempDir,
    provider: Arc<ScriptedProvider>,
    tools: fn(ProjectId) -> Vec<ToolRegistration>,
    (seat, task): (SeatId, TaskId),
) -> (Runtime, ProjectId, RouteId) {
    drain_fixture_at(root, provider, tools, (seat, task), ProjectId::new()).await
}

async fn drain_fixture_at(
    root: &TempDir,
    provider: Arc<ScriptedProvider>,
    tools: fn(ProjectId) -> Vec<ToolRegistration>,
    (seat, task): (SeatId, TaskId),
    project: ProjectId,
) -> (Runtime, ProjectId, RouteId) {
    let (runtime, project, route, _) =
        drain_fixture_at_with_store(root, provider, tools, (seat, task), project).await;
    (runtime, project, route)
}

async fn drain_fixture_at_with_store(
    root: &TempDir,
    provider: Arc<ScriptedProvider>,
    tools: fn(ProjectId) -> Vec<ToolRegistration>,
    (seat, task): (SeatId, TaskId),
    project: ProjectId,
) -> (Runtime, ProjectId, RouteId, Store) {
    let route = RouteId::from("primary");
    let provider_id = ProviderId::from("primary");
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let runtime = Runtime::new_with_tools(
        store.clone(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
        tools(project),
        None,
    )
    .unwrap();
    runtime
        .create_project(project, "Team".into(), root.path().into())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Manage team".into(), seat)
        .await
        .unwrap();
    (runtime, project, route, store)
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Both seats share one Runtime and scripted provider so schemas and durable effects can be compared."
)]
async fn worker_and_project_lead_both_use_team_tools() {
    let root = TempDir::new().unwrap();
    let project_root = root.path().join("project");
    let outside = root.path().join("outside");
    std::fs::create_dir(&project_root).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("outside.txt"), "outside sibling").unwrap();
    let project = ProjectId::new();
    let worker = SeatId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("worker-projects", "list_projects", serde_json::json!({})),
        tool_turn("worker-list", "project.list_seats", serde_json::json!({})),
        tool_turn(
            "worker-create",
            "project.create_pod",
            serde_json::json!({"name":"Worker pod"}),
        ),
        tool_turn(
            "worker-parent",
            "project.list_dir",
            serde_json::json!({"path":"../outside"}),
        ),
        text_turn("worker done"),
        tool_turn("lead-projects", "list_projects", serde_json::json!({})),
        tool_turn("lead-list", "project.list_seats", serde_json::json!({})),
        tool_turn(
            "lead-create",
            "project.create_pod",
            serde_json::json!({"name":"Lead pod"}),
        ),
        tool_turn(
            "lead-parent",
            "project.list_dir",
            serde_json::json!({"path":"../outside"}),
        ),
        text_turn("lead done"),
    ]));
    let provider_id = ProviderId::from("team-provider");
    let route_id = RouteId::from("team-route");
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route_id.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::project_list_seats(project)],
        None,
    )
    .unwrap();
    runtime
        .create_project(project, "Team".into(), project_root)
        .await
        .unwrap();
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    for seat in [worker, lead] {
        run_team_request(&runtime, project, seat, &route_id).await;
    }
    provider.requests(|requests| {
        let names = |index: usize| requests[index].tools.iter().map(|schema| schema.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names(0), names(5));
        assert!(names(0).contains(&"list_projects"));
        assert!(names(0).contains(&"answer_decision"));
        assert!(names(0).contains(&"project.list_seats"));
        assert!(names(0).contains(&"project.create_pod"));
        for index in [1, 6] {
            let roles = requests[index].messages.iter().map(Message::role).filter(|role| *role != Role::System).collect::<Vec<_>>();
            assert_eq!(roles, [Role::User, Role::Assistant, Role::Tool], "project-seat input must precede its tool call and result");
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| {
                matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content } if content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains(&project.to_string())))))
            }));
        }
        for index in [2, 7] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| {
                matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { .. }))
            }));
        }
        for index in [4, 9] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| {
                matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content } if content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains("outside.txt")))))
            }));
        }
    });
    let roster = runtime.project_roster(project, 100).await.unwrap();
    assert!(roster.pods.iter().any(|pod| pod.name == "Worker pod"));
    assert!(roster.pods.iter().any(|pod| pod.name == "Lead pod"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[test]
fn configured_tools_cannot_shadow_common_cross_project_tools() {
    let root = TempDir::new().unwrap();
    for name in [
        "list_projects",
        "answer_decision",
        "project.list_dir",
        "project.create_pod",
        "project.create_seat",
        "project.create_mission",
        "project.create_slice",
    ] {
        let registration = ToolRegistration::bounded_process(
            ProjectId::new(),
            root.path(),
            name,
            "/bin/echo",
            vec![],
            hull_runtime::ProcessLimits {
                timeout: std::time::Duration::from_secs(1),
                max_input_bytes: 100,
                max_output_bytes: 100,
                max_fixed_args_bytes: 100,
                max_fixed_args_count: 1,
            },
        )
        .unwrap();
        let runtime = Runtime::new_with_tools(
            Store::open(root.path().join(format!("{name}.sqlite"))).unwrap(),
            root.path().join("artifacts"),
            vec![],
            vec![],
            vec![registration],
            None,
        );
        assert!(matches!(
            runtime,
            Err(hull_runtime::RuntimeError::InvalidToolRegistration)
        ));
    }
}

#[tokio::test]
async fn project_listing_includes_projects_after_the_first_page() {
    let root = TempDir::new().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let project = ProjectId::new();
    std::fs::create_dir(root.path().join("first")).unwrap();
    store
        .create_project(
            project,
            "First project",
            &std::fs::canonicalize(root.path().join("first")).unwrap(),
        )
        .unwrap();
    let mut last = project;
    for index in 0..500 {
        last = ProjectId::new();
        store
            .create_project(
                last,
                &format!("Project {index}"),
                &root.path().join(format!("project-{index}")),
            )
            .unwrap();
    }
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("projects", "list_projects", serde_json::json!({})),
        text_turn("listed"),
    ]));
    let provider_id = ProviderId::from("projects-provider");
    let route = RouteId::from("projects-route");
    let runtime = Runtime::new(
        store,
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    runtime.pin_project_roots().await.unwrap();
    let worker = SeatId::new();
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    run_team_request(&runtime, project, worker, &route).await;
    provider.requests(|requests| {
        assert!(requests[1].messages.iter().flat_map(Message::content).any(|block| {
            matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content } if content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains(&last.to_string())))))
        }), "last project must not disappear behind the page boundary");
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise a lead brief through seat creation, a completed turn, and reopening the runtime."
)]
async fn hired_seat_receives_its_prior_brief_on_a_later_turn_after_reopen() {
    let root = TempDir::new().unwrap();
    let project = ProjectId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "create-seat",
            "project.create_seat",
            serde_json::json!({"name":"Helper", "instructions":"Investigate the blue garden gate", "icon":"telescope", "role_prompt":"You are the careful garden researcher."}),
        ),
        text_turn("Seat created"),
        text_turn("I have read the brief"),
        text_turn("Continuing the work"),
    ]));
    let route = RouteId::from("brief-route");
    let provider_id = ProviderId::from("brief-provider");
    let make_runtime = || {
        Runtime::new_with_tools(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            vec![Route::new(
                route.clone(),
                provider_id.clone(),
                "https://example.invalid",
                "scripted",
                None,
            )],
            vec![ProviderRegistration {
                id: provider_id.clone(),
                name: "scripted".into(),
                adapter: provider.clone(),
            }],
            vec![],
            None,
        )
        .unwrap()
    };
    let runtime = make_runtime();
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
    run_team_request(&runtime, project, lead, &route).await;
    let helper = runtime
        .project_roster(project, 100)
        .await
        .unwrap()
        .seats
        .into_iter()
        .find(|seat| seat.name == "Helper")
        .unwrap()
        .id;
    let wakes = runtime
        .pending_wakes_due(project, hull_core::Timestamp::now(), 10)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    let outcome = runtime
        .dispatch_wake(hull_runtime::WakeDispatchInput {
            project: Some(project),
            wake: wakes[0].clone(),
            route: Some(route.clone()),
            effort: None,
            max_output_tokens: Some(128),
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        hull_runtime::WakeDispatchOutcome::Dispatched { .. }
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    // This checks ordinary history after reopening, not cleared or compacted context.
    let runtime = make_runtime();
    let seats = runtime
        .seat_view_snapshot(project, 100)
        .await
        .unwrap()
        .seats;
    assert_eq!(
        seats
            .iter()
            .find(|seat| seat.seat == helper)
            .unwrap()
            .icon
            .as_deref(),
        Some("telescope")
    );
    let follow_up = TaskId::new();
    runtime
        .create_task(project, follow_up, "Follow up".into(), helper)
        .await
        .unwrap();
    runtime
        .send_to_seat_with_cancellation(
            hull_runtime::DeliverSeatMessageInput {
                seat: helper,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Continue".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::of_project(project), follow_up)),
                    route: route.clone(),
                    max_output_tokens: Some(128),
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    provider.requests(|requests| {
        assert_eq!(requests.len(), 4);
        assert!(format!("{:?}", requests[2].messages).contains("Investigate the blue garden gate"));
        assert!(format!("{:?}", requests[3].messages).contains("Investigate the blue garden gate"));
        assert!(format!("{:?}", requests[3].messages).contains("Continue"));
        for request in [&requests[2], &requests[3]] {
            assert!(request.messages.iter().any(|message| {
                message.role() == Role::System && message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text.contains("You are the careful garden researcher."))
                })
            }));
        }
    });
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise the seat creation and first-instruction tool through a worker run."
)]
async fn worker_can_create_a_seat_and_send_first_instructions() {
    let root = TempDir::new().unwrap();
    let project = ProjectId::new();
    let worker = SeatId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "create-seat",
            "project.create_seat",
            serde_json::json!({"name":"Helper", "instructions":"Inspect the issue"}),
        ),
        text_turn("done"),
        text_turn("Instructions received"),
    ]));
    let provider_id = ProviderId::from("seat-provider");
    let route = RouteId::from("seat-route");
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        vec![],
        None,
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route.clone()),
            configured_routes: vec![route.clone()],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .create_project(project, "Team".into(), root.path().to_owned())
        .await
        .unwrap();
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    run_team_request(&runtime, project, worker, &route).await;
    provider.requests(|requests| {
        assert!(requests[1].messages.iter().flat_map(Message::content).any(|block| {
            matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { .. }))
        }));
    });
    let roster = runtime.project_roster(project, 100).await.unwrap();
    let helper = roster
        .seats
        .iter()
        .find(|seat| seat.name == "Helper")
        .unwrap();
    let runs = runtime
        .seat_transcript_runs(Some(project), worker)
        .await
        .unwrap();
    let run = runs.last().unwrap().run;
    let transcript = runtime
        .transcript_content_page(Some(project), run, None, 100, 1024 * 1024)
        .await
        .unwrap();
    let call = transcript
        .blocks
        .iter()
        .flat_map(|block| block.message.content())
        .find_map(|block| match block {
            ContentBlock::ToolCall(call) if call.name() == "project.create_seat" => Some(call.id()),
            _ => None,
        })
        .unwrap();
    assert_eq!(helper.id, SeatId::from_uuid(call.as_uuid()));
    let helper_id = helper.id;
    assert_eq!(
        runtime
            .seat_model_selection(project, helper_id)
            .await
            .unwrap()
            .selection
            .current,
        None
    );
    let wakes = runtime
        .pending_wakes_due(project, hull_core::Timestamp::now(), 10)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    assert!(matches!(
        wakes[0].target,
        hull_core::WakeTarget::Project { seat, .. } if seat == helper_id
    ));
    let outcome = runtime
        .dispatch_wake(hull_runtime::WakeDispatchInput {
            project: Some(project),
            wake: wakes[0].clone(),
            route: None,
            effort: None,
            max_output_tokens: Some(128),
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        hull_runtime::WakeDispatchOutcome::Dispatched { .. }
    ));
    provider.requests(|requests| {
        assert!(format!("{:?}", requests[2].messages).contains("Inspect the issue"));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let selection = Store::open(root.path().join("store.sqlite"))
        .unwrap()
        .seat_model_selection(project, helper_id)
        .unwrap();
    assert_eq!(
        selection.current,
        Some(SeatModelRoute::new("seat-route").unwrap())
    );
    assert_eq!(selection.pending, None);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise worker and Hull explicit target directory reads with bounded results and unrestricted paths."
)]
async fn seats_list_an_explicit_project_root_with_bounded_and_unrestricted_paths() {
    let root = TempDir::new().unwrap();
    let source_root = root.path().join("source");
    let target_root = root.path().join("target");
    std::fs::create_dir_all(&source_root).unwrap();
    std::fs::create_dir_all(&target_root).unwrap();
    std::fs::write(source_root.join("source.txt"), "source fixture").unwrap();
    for name in ["alpha.txt", "beta.txt", "gamma.txt"] {
        std::fs::write(target_root.join(name), "fixture").unwrap();
    }
    std::os::unix::fs::symlink(&source_root, target_root.join("outside-link")).unwrap();
    let source = ProjectId::new();
    let target = ProjectId::new();
    let worker = SeatId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "bounded",
            "project.list_dir",
            serde_json::json!({"project_id":target, "max_entries":4}),
        ),
        tool_turn(
            "escape",
            "project.list_dir",
            serde_json::json!({"project_id":target, "path":"../source"}),
        ),
        tool_turn(
            "symlink",
            "project.list_dir",
            serde_json::json!({"project_id":target, "path":"outside-link"}),
        ),
        tool_turn(
            "missing",
            "project.list_dir",
            serde_json::json!({"project_id":ProjectId::new()}),
        ),
        tool_turn(
            "oversize",
            "project.list_dir",
            serde_json::json!({"project_id":target, "max_entries":501}),
        ),
        text_turn("worker done"),
        tool_turn(
            "hull",
            "project.list_dir",
            serde_json::json!({"project_id":target, "max_entries":4}),
        ),
        text_turn("hull done"),
        tool_turn(
            "replaced-root",
            "project.list_dir",
            serde_json::json!({"project_id":target}),
        ),
        text_turn("worker done"),
    ]));
    let provider_id = ProviderId::from("list-target-provider");
    let route = RouteId::from("list-target-route");
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        vec![],
        None,
    )
    .unwrap();
    runtime
        .create_project(source, "Source".into(), source_root)
        .await
        .unwrap();
    runtime
        .create_project(target, "Target".into(), target_root.clone())
        .await
        .unwrap();
    runtime
        .create_seat(source, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    run_team_request(&runtime, source, worker, &route).await;
    runtime
        .send_to_seat_with_cancellation(
            hull_runtime::DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "List target".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: route.clone(),
                    max_output_tokens: Some(128),
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    std::fs::rename(&target_root, root.path().join("old-target")).unwrap();
    std::os::unix::fs::symlink(root.path().join("source"), &target_root).unwrap();
    run_team_request(&runtime, source, worker, &route).await;
    provider.requests(|requests| {
        let outcomes = requests[5].messages.iter().flat_map(Message::content).filter_map(|block| {
            if let ContentBlock::ToolResult(result) = block { Some(result.outcome()) } else { None }
        }).collect::<Vec<_>>();
        assert!(matches!(outcomes.first(), Some(hull_core::ToolOutcome::Success { content }) if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("alpha.txt") && text.contains("entries omitted")))), "first list result: {:?}", outcomes.first());
        assert!(matches!(outcomes.get(1), Some(hull_core::ToolOutcome::Success { content }) if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("source.txt")))));
        assert!(matches!(outcomes.get(2), Some(hull_core::ToolOutcome::Success { content }) if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("source.txt")))));
        assert!(matches!(outcomes.get(3), Some(hull_core::ToolOutcome::Error { code, .. }) if code == "project_unavailable"));
        assert!(matches!(outcomes.get(4), Some(hull_core::ToolOutcome::Error { code, .. }) if code == "invalid_tool_arguments"));
        let worker_schema = requests[0].tools.iter().find(|schema| schema.name == "project.list_dir").unwrap();
        let hull_schema = requests[6].tools.iter().find(|schema| schema.name == "project.list_dir").unwrap();
        assert_eq!(worker_schema.schema, hull_schema.schema);
        let hull_result = requests[7].messages.iter().flat_map(Message::content).find_map(|block| {
            if let ContentBlock::ToolResult(result) = block { Some(result.outcome()) } else { None }
        });
        assert!(matches!(hull_result, Some(hull_core::ToolOutcome::Success { content }) if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("alpha.txt")))));
        let replaced = requests[9].messages.iter().flat_map(Message::content).filter_map(|block| {
            if let ContentBlock::ToolResult(result) = block { Some(result.outcome()) } else { None }
        }).next_back();
        assert!(matches!(replaced, Some(hull_core::ToolOutcome::Error { code, .. }) if code == "list_dir_failed"), "a replaced project root must not redirect the listing");
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Verify cross-project tool delivery, source identity and invalid target rollback together."
)]
async fn worker_sends_to_an_explicit_foreign_seat_with_replyable_identity() {
    let root = TempDir::new().unwrap();
    let source = ProjectId::new();
    let target = ProjectId::new();
    let sender = SeatId::new();
    let recipient = SeatId::new();
    let source_root = root.path().join("source");
    let target_root = root.path().join("target");
    std::fs::create_dir_all(&source_root).unwrap();
    std::fs::create_dir_all(&target_root).unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "valid",
            "send_message",
            serde_json::json!({"project_id":target, "seat_id":recipient, "text":"hello"}),
        ),
        tool_turn(
            "wrong-target",
            "send_message",
            serde_json::json!({"project_id":source, "seat_id":recipient, "text":"must not save"}),
        ),
        text_turn("done"),
    ]));
    let provider_id = ProviderId::from("message-provider");
    let route = RouteId::from("message-route");
    let reply_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "reply",
            "send_message",
            serde_json::json!({"project_id":source, "seat_id":sender, "text":"reply received"}),
        ),
        text_turn("replied"),
    ]));
    let reply_provider_id = ProviderId::from("reply-provider");
    let reply_route = RouteId::from("reply-route");
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let runtime = Runtime::new_with_tools(
        store.clone(),
        root.path().join("artifacts"),
        vec![
            Route::new(
                route.clone(),
                provider_id.clone(),
                "https://example.invalid",
                "scripted",
                None,
            ),
            Route::new(
                reply_route.clone(),
                reply_provider_id.clone(),
                "https://example.invalid",
                "scripted",
                None,
            ),
        ],
        vec![
            ProviderRegistration {
                id: provider_id,
                name: "scripted".into(),
                adapter: provider.clone(),
            },
            ProviderRegistration {
                id: reply_provider_id,
                name: "reply".into(),
                adapter: reply_provider.clone(),
            },
        ],
        vec![
            ToolRegistration::project_send_message(source),
            ToolRegistration::project_send_message(target),
        ],
        None,
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(route.clone()),
            configured_routes: vec![route.clone(), reply_route.clone()],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .create_project(source, "Source".into(), source_root)
        .await
        .unwrap();
    runtime
        .create_project(target, "Target".into(), target_root)
        .await
        .unwrap();
    runtime
        .create_seat(source, sender, "Sender".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_seat(target, recipient, "Recipient".into(), "worker".into())
        .await
        .unwrap();
    let revision = runtime
        .seat_model_selection(target, recipient)
        .await
        .unwrap()
        .selection
        .revision;
    runtime
        .request_seat_model_change(
            target,
            recipient,
            revision,
            hull_core::SeatModelRoute::new(reply_route.as_str()).unwrap(),
        )
        .await
        .unwrap();
    let mut admitted = hull_runtime::testing::run_starts(&runtime);
    run_team_request(&runtime, source, sender, &route).await;
    let (received, reply) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let mut received = None;
        loop {
            let event = admitted.recv().await.unwrap();
            if event.owner == recipient {
                received = runtime
                    .run_record(event.project, event.run)
                    .await
                    .unwrap()
                    .unwrap()
                    .context
                    .task();
            } else if event.owner == sender && received.is_some() {
                break (
                    received.unwrap(),
                    runtime
                        .run_record(event.project, event.run)
                        .await
                        .unwrap()
                        .unwrap()
                        .context
                        .task()
                        .unwrap(),
                );
            }
        }
    })
    .await
    .expect("recipient and reply must both be admitted");
    provider.requests(|requests| {
        let outcomes = requests[2]
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| {
                if let ContentBlock::ToolResult(result) = block {
                    Some(result.outcome())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert!(matches!(
            outcomes.first(),
            Some(hull_core::ToolOutcome::Success { .. })
        ));
        assert!(matches!(
            outcomes.get(1),
            Some(hull_core::ToolOutcome::Error { .. })
        ));
    });
    let input = runtime
        .task_execution_input(target, received)
        .await
        .unwrap();
    assert_eq!(input.messages.len(), 1, "the recipient gets one message");
    assert_eq!(input.messages[0].sender_label(), Some("Sender"));
    let text = input
        .messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| {
            if let ContentBlock::Text { text } = block {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Sender on Source"));
    assert!(text.contains(&source.to_string()) && text.contains(&sender.to_string()));
    let reply_input = runtime.task_execution_input(source, reply).await.unwrap();
    assert_eq!(reply_input.messages.len(), 1, "the sender gets one reply");
    assert_eq!(reply_input.messages[0].sender_label(), Some("Recipient"));
    assert!(reply_input.messages.iter().flat_map(Message::content).any(|block| matches!(block,
        ContentBlock::Text { text } if text.contains("Recipient on Target") && text.contains("reply received")
    )));
    assert!(store.pending_messages(Some(source)).unwrap().is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn run_team_request(runtime: &Runtime, project: ProjectId, seat: SeatId, route: &RouteId) {
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Manage team".into(), seat)
        .await
        .unwrap();
    runtime
        .generate(
            seat,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: route.clone(),
                max_output_tokens: Some(128),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "List seats and create a pod".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn public_runtime_creates_and_reads_project_roster_across_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();

    let runtime = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    runtime
        .create_project(project, "Runtime project".into(), std::env::temp_dir())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Runtime seat".into(), "implementer".into())
        .await
        .unwrap();
    let before_restart = runtime.project_roster(project, 10).await.unwrap();
    assert_eq!(before_restart.project.name, "Runtime project");
    assert_eq!(before_restart.seats.len(), 1);
    assert_eq!(before_restart.seats[0].id, seat);
    assert_eq!(before_restart.seats[0].role, "implementer");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    assert_eq!(
        reopened.project_roster(project, 10).await.unwrap(),
        before_restart
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_runtime_rejects_invalid_project_roots_without_committing() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let file_root = directory.path().join("not-a-directory");
    std::fs::write(&file_root, "file").unwrap();
    let runtime = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();

    for root in [directory.path().join("missing"), file_root] {
        assert!(matches!(
            runtime
                .create_project(ProjectId::new(), "Invalid root".into(), root)
                .await,
            Err(hull_runtime::RuntimeError::InvalidProjectRoot)
        ));
        assert_eq!(
            runtime.list_projects(0, 10).await.unwrap().projects,
            Vec::new()
        );
    }

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
