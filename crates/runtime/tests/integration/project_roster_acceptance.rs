use hull_core::{ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_calls_turn, tool_turn},
};
use hull_store::Store;
use std::sync::Arc;
use tempfile::TempDir;

mod archived_target;
mod common_catalog;
mod task_scope;
mod team_management;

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
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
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
async fn admitted_seat_creation_assigns_pod_and_holds_first_instructions_during_drain() {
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
    let database = root.path().join("hull.sqlite");
    let store = Store::open(&database).unwrap();
    store
        .create_project(project, "Team", &root.path().canonicalize().unwrap())
        .unwrap();
    store
        .create_pod(hull_core::CreatePodInput {
            project,
            pod,
            name: "Build".into(),
            actor: hull_core::Actor::User,
        })
        .unwrap();
    drop(store);
    let runtime = Runtime::open_with_providers(
        root.path(),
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
    .await
    .unwrap();
    runtime.pin_project_roots().await.unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Manage team".into(), seat)
        .await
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
    let reopened = Store::open(&database).unwrap();
    let roster = reopened.project_roster(project, 100).unwrap();
    let helpers: Vec<_> = roster
        .seats
        .iter()
        .filter(|seat| seat.name == "Helper")
        .collect();
    assert_eq!(helpers.len(), 1);
    assert_eq!(helpers[0].pod, Some(pod));
    // Creating the seat started no work; its brief leads the first task it is given.
    assert!(
        reopened
            .pending_wakes_due(project, hull_core::Timestamp::now(), 10)
            .unwrap()
            .is_empty()
    );
    let first = TaskId::new();
    reopened
        .create_task_with_input(hull_store::CreateTaskWithInput {
            project,
            task: first,
            title: "First assignment".into(),
            owner: helpers[0].id,
            input: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Start here.".into(),
                }],
            )],
        })
        .unwrap();
    let input = format!(
        "{:?}",
        reopened.task_input(project, first).unwrap().unwrap()
    );
    assert!(input.contains("Inspect the issue") && input.contains("Start here."));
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
        (worker, initial_task, source),
        None,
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
    let (seat, task, project) = (SeatId::new(), TaskId::new(), ProjectId::new());
    {
        let path = root.path().canonicalize().unwrap();
        let store = Store::open(path.join("hull.sqlite")).unwrap();
        store.create_project(project, "Team", &path).unwrap();
        for index in 0..500 {
            store
                .create_seat(project, SeatId::new(), &format!("Worker {index}"), "worker")
                .unwrap();
        }
    }
    let (runtime, project, route) = drain_fixture_at(
        &root,
        provider.clone(),
        |project| vec![ToolRegistration::project_list_active_work(project)],
        (seat, task, project),
        None,
    )
    .await;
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
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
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

/// Holds one model response that calls `calls`, starts Drain, then releases it: every tool call in
/// the already-admitted turn must still succeed, while a new public read is rejected.
async fn drain_fixture(
    root: &TempDir,
    provider: Arc<ScriptedProvider>,
    tools: fn(ProjectId) -> Vec<ToolRegistration>,
    (seat, task): (SeatId, TaskId),
) -> (Runtime, ProjectId, RouteId) {
    drain_fixture_at(root, provider, tools, (seat, task, ProjectId::new()), None).await
}

async fn drain_fixture_at(
    root: &TempDir,
    provider: Arc<ScriptedProvider>,
    tools: fn(ProjectId) -> Vec<ToolRegistration>,
    (seat, task, project): (SeatId, TaskId, ProjectId),
    pod: Option<hull_core::PodId>,
) -> (Runtime, ProjectId, RouteId) {
    let route = RouteId::from("primary");
    let provider_id = ProviderId::from("primary");
    if let Some(pod) = pod {
        let store = Store::open(root.path().join("hull.sqlite")).unwrap();
        store
            .create_project(project, "Team", &root.path().canonicalize().unwrap())
            .unwrap();
        store
            .create_pod(hull_core::CreatePodInput {
                project,
                pod,
                name: "Build".into(),
                actor: hull_core::Actor::User,
            })
            .unwrap();
    }
    let runtime = Runtime::open_with_tools(
        root.path(),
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
    .await
    .unwrap();
    if pod.is_some() {
        runtime.pin_project_roots().await.unwrap();
    } else {
        runtime
            .create_project(project, "Team".into(), root.path().into())
            .await
            .unwrap();
    }
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Manage team".into(), seat)
        .await
        .unwrap();
    (runtime, project, route)
}

#[tokio::test]
async fn configured_tools_cannot_shadow_common_cross_project_tools() {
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
        let data_dir = root.path().join(name);
        std::fs::create_dir(&data_dir).unwrap();
        let runtime =
            Runtime::open_with_tools(&data_dir, vec![], vec![], vec![registration], None).await;
        assert!(matches!(
            runtime,
            Err(hull_runtime::RuntimeError::InvalidToolRegistration)
        ));
    }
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
