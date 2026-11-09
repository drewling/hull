use futures_util::stream;
use hull_core::{
    AttemptId, CacheWriteDetails, CommandId, ContentBlock, ContentHash, EventCursor, Message,
    MessageId, ProjectId, ProjectRelativePath, QueueItemId, Role, RunId, RunState, Scope, SeatId,
    SourceRevision, TaskId, TokenUsage,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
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

struct MultiTurnUsageProvider {
    calls: AtomicUsize,
}

impl Provider for MultiTurnUsageProvider {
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
            let mut events = if call == 0 {
                let provider_call_id = hull_core::ProviderCallId::new("write-for-cost").unwrap();
                let arguments = serde_json::json!({
                    "path": "usage/cost.txt",
                    "content": "priced tool turn",
                    "expected_hash": null
                });
                vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "project.write_file".to_owned(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: serde_json::to_string(&arguments).unwrap(),
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "project.write_file".to_owned(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 1_000_000,
                        output: 0,
                        cache_read: Some(100_000),
                        cache_write: Some(20_000),
                        cache_write_details: Some(CacheWriteDetails::Anthropic {
                            cache_write_5m: Some(20_000),
                            cache_write_1h: Some(0),
                        }),
                    })),
                ]
            } else {
                vec![
                    Ok(ProviderEvent::TextDelta("priced answer".to_owned())),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 500_000,
                        output: 200_000,
                        cache_read: Some(50_000),
                        cache_write: Some(10_000),
                        cache_write_details: Some(CacheWriteDetails::Anthropic {
                            cache_write_5m: Some(0),
                            cache_write_1h: Some(10_000),
                        }),
                    })),
                ]
            };
            events.push(Ok(ProviderEvent::Completed));
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
    }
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
        Box::pin(async move {
            if failure {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 4,
                        output: 0,
                        cache_read: Some(0),
                        cache_write: Some(0),
                        cache_write_details: None,
                    })),
                    Err(ProviderError::Transient),
                ])) as ProviderStream)
            } else {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("secondary completed".to_owned())),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 8,
                        output: 3,
                        cache_read: Some(0),
                        cache_write: Some(0),
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
}

fn route(route: &str, provider: &str, model: &str) -> Route {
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
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "Fallback owner".to_owned(),
            role: "implementer".to_owned(),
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
    assert_eq!(usage[0].route.model, "claude-sonnet-5-5");
    assert_eq!(usage[0].tokens.as_ref().unwrap().input, 4);
    assert_eq!(usage[1].attempt, attempts[1]);
    assert_eq!(usage[1].route.model, "gpt-6-astra");
    assert_eq!(usage[1].tokens.as_ref().unwrap().input, 8);
}

fn assert_reopened_usage(database: &std::path::Path, project: ProjectId, run: RunId) {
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
    let events = reopened_store
        .events_after(project, EventCursor::ZERO, 10_000)
        .unwrap();
    let usage = events
        .events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            hull_core::DomainEvent::UsageRecorded { usage, .. } if usage.run == run => Some(usage),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(usage.len(), 2);
    assert_eq!(usage[0].route.provider, "anthropic");
    assert_eq!(
        usage[0].route.price_catalog_revision.as_deref(),
        Some(hull_providers::PRICE_CATALOG_REVISION)
    );
    assert_eq!(usage[0].cost.as_ref().unwrap().micros, 8);
    assert_eq!(usage[1].route.provider, "openai");
    assert_eq!(
        usage[1].route.price_catalog_revision.as_deref(),
        Some(hull_providers::PRICE_CATALOG_REVISION)
    );
    assert_eq!(usage[1].cost.as_ref().unwrap().micros, 230);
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
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "Fallback owner".to_owned(),
            role: "implementer".to_owned(),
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
async fn public_runtime_falls_back_after_transient_failure_and_persists_usage() {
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
    });
    let secondary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: false,
    });
    let runtime = Runtime::new(
        store,
        root.path().join("artifacts"),
        vec![
            route("primary-route", "anthropic", "claude-sonnet-5-5"),
            route("secondary-route", "openai", "gpt-6-astra"),
        ],
        vec![
            ProviderRegistration {
                id: ProviderId::from("anthropic"),
                name: "anthropic".to_owned(),
                adapter: primary.clone(),
            },
            ProviderRegistration {
                id: ProviderId::from("openai"),
                name: "openai".to_owned(),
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
    runtime.submit(command()).await.unwrap();
    assert_eq!(primary.calls.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.calls.load(Ordering::SeqCst), 1);

    assert_usage_recorded(&observer, project, run, [first_attempt, second_attempt]);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(observer);
    assert_reopened_usage(&database, project, run);
}

#[path = "route_fallback/stopping.rs"]
mod stopping;

#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime and reopened-SQLite journey proves multi-turn usage completeness and cost persistence."
)]
async fn assert_multiturn_usage_cost() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("store.sqlite");
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let task = TaskId::new();
    let owner = SeatId::new();
    let run = RunId::new();
    let first_attempt = AttemptId::new();
    let second_attempt = AttemptId::new();
    let primary = Arc::new(MultiTurnUsageProvider {
        calls: AtomicUsize::new(0),
    });
    let unused_secondary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: false,
    });
    let store = Store::open(&database).unwrap();
    let observer = store.clone();
    let runtime = Runtime::new_with_tools(
        store,
        root.path().join("artifacts"),
        vec![
            tool_route("primary-route", "anthropic", "claude-sonnet-5-5"),
            tool_route("secondary-route", "openai", "gpt-6-astra"),
        ],
        vec![
            ProviderRegistration {
                id: ProviderId::from("anthropic"),
                name: "anthropic".to_owned(),
                adapter: primary.clone(),
            },
            ProviderRegistration {
                id: ProviderId::from("openai"),
                name: "openai".to_owned(),
                adapter: unused_secondary.clone(),
            },
        ],
        vec![hull_runtime::ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    )
    .unwrap();
    create_project_and_task(
        &runtime,
        project,
        task,
        owner,
        "Usage cost project",
        "Accumulate usage across tool turns",
    )
    .await;

    let generation = runtime
        .submit(generate_routes_command(GenerationIds {
            command_id: CommandId::new(),
            project,
            task,
            owner,
            run,
            attempts: [first_attempt, second_attempt],
            message_id: MessageId::new(),
        }))
        .await;
    generation.unwrap();
    assert_eq!(primary.calls.load(Ordering::SeqCst), 2);
    assert_eq!(unused_secondary.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        fs::read_to_string(project_root.join("usage/cost.txt")).unwrap(),
        "priced tool turn"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(observer);

    let reopened = Store::open(&database).unwrap();
    let events = reopened
        .events_after(project, EventCursor::ZERO, 10_000)
        .unwrap();
    let usage = events
        .events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            hull_core::DomainEvent::UsageRecorded { usage, .. } if usage.run == run => Some(usage),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(usage.len(), 1);
    let record = usage[0];
    assert_eq!(record.attempt, first_attempt);
    assert_eq!(record.route.provider, "anthropic");
    assert_eq!(record.route.model, "claude-sonnet-5-5");
    assert_eq!(
        record.route.price_catalog_revision.as_deref(),
        Some(hull_providers::PRICE_CATALOG_REVISION)
    );
    let tokens = record.tokens.as_ref().unwrap();
    assert_eq!(tokens.input, 1_500_000);
    assert_eq!(tokens.output, 200_000);
    assert_eq!(tokens.cache_read, Some(150_000));
    assert_eq!(tokens.cache_write, Some(30_000));
    let details = tokens.cache_write_details.as_ref().unwrap();
    assert!(matches!(
        details,
        CacheWriteDetails::Anthropic {
            cache_write_5m,
            cache_write_1h
        } if (*cache_write_5m, *cache_write_1h) == (Some(20_000), Some(10_000))
    ));
    assert_eq!(record.cost.as_ref().unwrap().micros, 5_105_000);
}

#[tokio::test]
async fn public_runtime_accumulates_multiturn_usage_and_persists_catalog_cost() {
    Box::pin(assert_multiturn_usage_cost()).await;
}
