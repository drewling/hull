use futures_util::stream;
use hull_core::{
    AttemptId, AttemptState, CommandId, ContentBlock, ContentHash, EventCursor, Message, MessageId,
    ProjectId, ProjectRelativePath, QueueItemId, Role, RunId, RunState, Scope, SeatId,
    SourceRevision, TaskId, TokenUsage,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, DisclosureApprovals,
    DisclosureCategory, Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId,
    ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, RuntimeError, ShutdownMode};
use hull_store::Store;
use std::fs;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

struct FallbackProvider {
    calls: AtomicUsize,
    failure: bool,
    rate_limited: bool,
}

struct AuthenticationFailureProvider {
    calls: AtomicUsize,
}

struct ToolThenTransientProvider {
    calls: AtomicUsize,
}

struct WaitingProvider {
    calls: AtomicUsize,
    started: Arc<Notify>,
}

impl Provider for WaitingProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.started.notify_one();
        Box::pin(async move {
            cancellation.cancelled().await;
            Err(ProviderError::Cancelled)
        })
    }
}

impl Provider for ToolThenTransientProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if call == 0 {
                let provider_call_id = hull_core::ProviderCallId::new("committed-write").unwrap();
                let arguments = serde_json::json!({
                    "path": "notes/fallback.txt",
                    "content": "primary effect committed",
                    "expected_hash": null
                });
                let fragment = serde_json::to_string(&arguments).unwrap();
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "project.write_file".to_owned(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "project.write_file".to_owned(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            } else {
                Ok(Box::pin(stream::iter(vec![Err(ProviderError::Transient)])) as ProviderStream)
            }
        })
    }
}

impl Provider for AuthenticationFailureProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(ProviderError::Authentication) })
    }
}

impl Provider for FallbackProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let failure = self.failure;
        let rate_limited = self.rate_limited;
        Box::pin(async move {
            if failure {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 4,
                        output: 0,
                        cache_read: 0,
                        cache_write: 0,
                    })),
                    Err(if rate_limited {
                        ProviderError::RateLimited { retry_after: None }
                    } else {
                        ProviderError::Transient
                    }),
                ])) as ProviderStream)
            } else {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("secondary completed".to_owned())),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 8,
                        output: 3,
                        cache_read: 0,
                        cache_write: 0,
                    })),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
}

fn route(route: &str, provider: &str, model: &str) -> Route {
    route_with_approvals(
        route,
        provider,
        model,
        DisclosureApprovals::from_iter([DisclosureCategory::Project]),
    )
}

fn route_with_approvals(
    route: &str,
    provider: &str,
    model: &str,
    approvals: DisclosureApprovals,
) -> Route {
    Route::new(
        RouteId::from(route),
        ProviderId::from(provider),
        "https://example.invalid",
        model,
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([Capability::Streaming]),
        },
        approvals,
    )
}

fn tool_route(route: &str, provider: &str, model: &str) -> Route {
    Route::new(
        RouteId::from(route),
        ProviderId::from(provider),
        "https://example.invalid",
        model,
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
        DisclosureApprovals::from_iter([DisclosureCategory::Project]),
    )
}

async fn setup_runtime(
    root: &tempfile::TempDir,
    primary: Arc<dyn Provider>,
    secondary: Arc<dyn Provider>,
    secondary_route: Route,
) -> (Runtime, ProjectId, TaskId, SeatId) {
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let primary_route = route("primary-route", "primary-provider", "primary-model");
    let project = ProjectId::new();
    let task = TaskId::new();
    let owner = SeatId::new();
    let runtime = Runtime::new(
        store,
        root.path().join("artifacts"),
        vec![primary_route, secondary_route],
        vec![
            ProviderRegistration {
                id: ProviderId::from("primary-provider"),
                name: "primary".to_owned(),
                adapter: primary,
            },
            ProviderRegistration {
                id: ProviderId::from("secondary-provider"),
                name: "secondary".to_owned(),
                adapter: secondary,
            },
        ],
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Fallback behavior project".to_owned(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Verify provider fallback behavior".to_owned(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await
        .unwrap();
    (runtime, project, task, owner)
}

fn route_source() -> SourceRevision {
    SourceRevision::new(
        ProjectRelativePath::new("routes/qa.toml").unwrap(),
        ContentHash::sha256(b"ordered fallback route set: primary, secondary"),
    )
}

#[derive(Clone, Copy)]
struct GenerationIds {
    command_id: CommandId,
    project: ProjectId,
    task: TaskId,
    owner: SeatId,
    run: RunId,
    attempts: [AttemptId; 2],
    message_id: MessageId,
}

fn generate_routes_command(ids: GenerationIds) -> RuntimeCommand {
    RuntimeCommand::GenerateRoutes {
        command_id: ids.command_id,
        run: ids.run,
        task: ids.task,
        scope: Scope::new(ids.project, None, None).unwrap(),
        owner: ids.owner,
        routes: vec![
            (ids.attempts[0], RouteId::from("primary-route")),
            (ids.attempts[1], RouteId::from("secondary-route")),
        ],
        route_source: route_source(),
        messages: vec![Message::new(
            ids.message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: "answer briefly".to_owned(),
            }],
        )],
        max_output_tokens: Some(32),
    }
}

fn assert_usage_recorded(
    observer: &Store,
    project: ProjectId,
    run: RunId,
    attempts: [AttemptId; 2],
) {
    let events = observer
        .events_after(project, EventCursor::ZERO, 10_000)
        .unwrap();
    let usage = events
        .events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            hull_core::DomainEvent::UsageRecorded { usage, .. } if usage.run == run => {
                Some(usage.clone())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(usage.len(), 2);
    assert_eq!(usage[0].attempt, attempts[0]);
    assert_eq!(usage[0].route.model, "primary-model");
    assert_eq!(usage[0].tokens.as_ref().unwrap().input, 4);
    assert_eq!(usage[1].attempt, attempts[1]);
    assert_eq!(usage[1].route.model, "secondary-model");
    assert_eq!(usage[1].tokens.as_ref().unwrap().input, 8);
}

fn assert_reopened_attempts(
    database: &std::path::Path,
    project: ProjectId,
    run: RunId,
    attempts: [AttemptId; 2],
) {
    let reopened_store = Store::open(database).unwrap();
    let snapshot = reopened_store.startup_snapshot(project, 100).unwrap();
    assert_eq!(
        snapshot
            .runs
            .iter()
            .find(|record| record.context.run == run)
            .unwrap()
            .state,
        RunState::Completed
    );
    let records = snapshot
        .attempts
        .iter()
        .filter(|record| record.run == run)
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].attempt, attempts[0]);
    assert_eq!(records[0].state, AttemptState::Failed);
    assert_eq!(records[0].route.route, "primary-route");
    assert_eq!(records[1].attempt, attempts[1]);
    assert_eq!(records[1].state, AttemptState::Completed);
    assert_eq!(records[1].route.route, "secondary-route");
}

async fn create_project_and_task(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    owner: SeatId,
    project_name: &str,
    task_title: &str,
) {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: project_name.to_owned(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: task_title.to_owned(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn public_runtime_falls_back_after_transient_failure_and_replays_from_sqlite() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("store.sqlite");
    let project = ProjectId::new();
    let task = TaskId::new();
    let owner = SeatId::new();
    let run = RunId::new();
    let first_attempt = AttemptId::new();
    let second_attempt = AttemptId::new();
    let command_id = CommandId::new();
    let message_id = MessageId::new();
    let store = Store::open(&database).unwrap();
    let observer = store.clone();
    let primary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: true,
        rate_limited: false,
    });
    let secondary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: false,
        rate_limited: false,
    });
    let runtime = Runtime::new(
        store,
        root.path().join("artifacts"),
        vec![
            route("primary-route", "primary-provider", "primary-model"),
            route("secondary-route", "secondary-provider", "secondary-model"),
        ],
        vec![
            ProviderRegistration {
                id: ProviderId::from("primary-provider"),
                name: "primary".to_owned(),
                adapter: primary.clone(),
            },
            ProviderRegistration {
                id: ProviderId::from("secondary-provider"),
                name: "secondary".to_owned(),
                adapter: secondary.clone(),
            },
        ],
    )
    .unwrap();
    create_project_and_task(
        &runtime,
        project,
        task,
        owner,
        "Fallback acceptance project",
        "Verify ordered provider fallback",
    )
    .await;

    let command = || {
        generate_routes_command(GenerationIds {
            command_id,
            project,
            task,
            owner,
            run,
            attempts: [first_attempt, second_attempt],
            message_id,
        })
    };
    let receipt = runtime.submit(command()).await.unwrap();
    assert!(receipt.last_cursor.is_some());
    assert_eq!(primary.calls.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.calls.load(Ordering::SeqCst), 1);

    assert_usage_recorded(&observer, project, run, [first_attempt, second_attempt]);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(observer);
    assert_reopened_attempts(&database, project, run, [first_attempt, second_attempt]);

    let replay_runtime = Runtime::new(
        Store::open(&database).unwrap(),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    assert_eq!(replay_runtime.submit(command()).await.unwrap(), receipt);
    assert_eq!(primary.calls.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.calls.load(Ordering::SeqCst), 1);
    let mut reordered = command();
    if let RuntimeCommand::GenerateRoutes { routes, .. } = &mut reordered {
        routes.reverse();
    } else {
        unreachable!("the acceptance command uses the ordered route API");
    }
    assert!(matches!(
        replay_runtime.submit(reordered).await,
        Err(RuntimeError::Store(
            hull_store::StoreError::CommandPayloadConflict
        ))
    ));
    replay_runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_runtime_falls_back_after_rate_limit() {
    let root = tempfile::tempdir().unwrap();
    let primary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: true,
        rate_limited: true,
    });
    let secondary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: false,
        rate_limited: false,
    });
    let (runtime, project, task, owner) = setup_runtime(
        &root,
        primary.clone(),
        secondary.clone(),
        route("secondary-route", "secondary-provider", "secondary-model"),
    )
    .await;
    runtime
        .submit(generate_routes_command(GenerationIds {
            command_id: CommandId::new(),
            project,
            task,
            owner,
            run: RunId::new(),
            attempts: [AttemptId::new(), AttemptId::new()],
            message_id: MessageId::new(),
        }))
        .await
        .unwrap();
    assert_eq!(primary.calls.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.calls.load(Ordering::SeqCst), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_runtime_does_not_fallback_after_authentication_failure() {
    let root = tempfile::tempdir().unwrap();
    let primary = Arc::new(AuthenticationFailureProvider {
        calls: AtomicUsize::new(0),
    });
    let secondary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: false,
        rate_limited: false,
    });
    let (runtime, project, task, owner) = setup_runtime(
        &root,
        primary.clone(),
        secondary.clone(),
        route("secondary-route", "secondary-provider", "secondary-model"),
    )
    .await;
    let run = RunId::new();
    let result = runtime
        .submit(generate_routes_command(GenerationIds {
            command_id: CommandId::new(),
            project,
            task,
            owner,
            run,
            attempts: [AttemptId::new(), AttemptId::new()],
            message_id: MessageId::new(),
        }))
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Authentication))
    ));
    assert_eq!(primary.calls.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.calls.load(Ordering::SeqCst), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_runtime_prevalidates_every_route_before_calling_primary() {
    let root = tempfile::tempdir().unwrap();
    let primary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: true,
        rate_limited: false,
    });
    let secondary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: false,
        rate_limited: false,
    });
    let (runtime, project, task, owner) = setup_runtime(
        &root,
        primary.clone(),
        secondary.clone(),
        route_with_approvals(
            "secondary-route",
            "secondary-provider",
            "secondary-model",
            DisclosureApprovals::default(),
        ),
    )
    .await;
    let result = runtime
        .submit(generate_routes_command(GenerationIds {
            command_id: CommandId::new(),
            project,
            task,
            owner,
            run: RunId::new(),
            attempts: [AttemptId::new(), AttemptId::new()],
            message_id: MessageId::new(),
        }))
        .await;
    assert!(matches!(result, Err(RuntimeError::DisclosureNotApproved)));
    assert_eq!(primary.calls.load(Ordering::SeqCst), 0);
    assert_eq!(secondary.calls.load(Ordering::SeqCst), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_runtime_does_not_fallback_after_committing_a_tool_effect() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let task = TaskId::new();
    let owner = SeatId::new();
    let primary = Arc::new(ToolThenTransientProvider {
        calls: AtomicUsize::new(0),
    });
    let secondary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: false,
        rate_limited: false,
    });
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![
            tool_route("primary-route", "primary-provider", "primary-model"),
            tool_route("secondary-route", "secondary-provider", "secondary-model"),
        ],
        vec![
            ProviderRegistration {
                id: ProviderId::from("primary-provider"),
                name: "primary".to_owned(),
                adapter: primary.clone(),
            },
            ProviderRegistration {
                id: ProviderId::from("secondary-provider"),
                name: "secondary".to_owned(),
                adapter: secondary.clone(),
            },
        ],
        vec![hull_runtime::ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Committed effect project".to_owned(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Do not replay a committed tool effect".to_owned(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await
        .unwrap();
    let result = runtime
        .submit(generate_routes_command(GenerationIds {
            command_id: CommandId::new(),
            project,
            task,
            owner,
            run: RunId::new(),
            attempts: [AttemptId::new(), AttemptId::new()],
            message_id: MessageId::new(),
        }))
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Transient))
    ));
    assert_eq!(primary.calls.load(Ordering::SeqCst), 2);
    assert_eq!(secondary.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        fs::read_to_string(project_root.join("notes/fallback.txt")).unwrap(),
        "primary effect committed"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_runtime_cancellation_prevents_the_next_fallback_route() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let project = ProjectId::new();
    let task = TaskId::new();
    let owner = SeatId::new();
    let primary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: true,
        rate_limited: false,
    });
    let second_started = Arc::new(Notify::new());
    let second = Arc::new(WaitingProvider {
        calls: AtomicUsize::new(0),
        started: second_started.clone(),
    });
    let third = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: false,
        rate_limited: false,
    });
    let runtime = Runtime::new(
        store,
        root.path().join("artifacts"),
        vec![
            route("primary-route", "primary-provider", "primary-model"),
            route("secondary-route", "secondary-provider", "secondary-model"),
            route("tertiary-route", "tertiary-provider", "tertiary-model"),
        ],
        vec![
            ProviderRegistration {
                id: ProviderId::from("primary-provider"),
                name: "primary".to_owned(),
                adapter: primary.clone(),
            },
            ProviderRegistration {
                id: ProviderId::from("secondary-provider"),
                name: "secondary".to_owned(),
                adapter: second.clone(),
            },
            ProviderRegistration {
                id: ProviderId::from("tertiary-provider"),
                name: "tertiary".to_owned(),
                adapter: third.clone(),
            },
        ],
    )
    .unwrap();
    create_project_and_task(
        &runtime,
        project,
        task,
        owner,
        "Fallback cancellation project",
        "Cancel before the final fallback",
    )
    .await;
    let run = RunId::new();
    let mut command = generate_routes_command(GenerationIds {
        command_id: CommandId::new(),
        project,
        task,
        owner,
        run,
        attempts: [AttemptId::new(), AttemptId::new()],
        message_id: MessageId::new(),
    });
    if let RuntimeCommand::GenerateRoutes { routes, .. } = &mut command {
        routes.push((AttemptId::new(), RouteId::from("tertiary-route")));
    } else {
        unreachable!("the acceptance command uses the ordered route API");
    }
    let generate_runtime = runtime.clone();
    let generate = tokio::spawn(async move { generate_runtime.submit(command).await });
    tokio::time::timeout(std::time::Duration::from_secs(2), second_started.notified())
        .await
        .expect("the second provider should begin after the primary transient error");
    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap();
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(2), generate)
            .await
            .unwrap()
            .unwrap(),
        Err(RuntimeError::Provider(ProviderError::Cancelled))
    ));
    assert_eq!(primary.calls.load(Ordering::SeqCst), 1);
    assert_eq!(second.calls.load(Ordering::SeqCst), 1);
    assert_eq!(third.calls.load(Ordering::SeqCst), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
