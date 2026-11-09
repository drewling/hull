use super::*;
use futures_util::stream;
use hull_core::{
    ContentHash, MessageId, ProjectRelativePath, ProviderCallId, Role, ToolOutcome, ToolSchema,
};
use hull_providers::{
    CapabilityAvailability, ProviderFuture, ProviderId, RouteCapabilities, RouteId,
};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize},
    },
};

fn write_hook_config(directory: &std::path::Path, config: &serde_json::Value) {
    std::fs::write(
        directory.join("hooks.json"),
        serde_json::to_vec(config).unwrap(),
    )
    .unwrap();
}

#[path = "tests/cli_task_input.rs"]
mod cli_task_input;
#[path = "tests/context_compaction_runtime.rs"]
mod context_compaction_runtime;
#[path = "tests/generation_routes.rs"]
mod generation_routes;
#[path = "tests/hooks_acceptance.rs"]
mod hooks_acceptance;
#[path = "tests/project_file_tools.rs"]
mod project_file_tools;
#[path = "tests/provider_impls.rs"]
mod provider_impls;
#[path = "tests/routine_cancellation.rs"]
mod routine_cancellation;
#[path = "tests/seat_control_lifecycle.rs"]
mod seat_control_lifecycle;
#[path = "tests/tool_effects.rs"]
mod tool_effects;
#[path = "tests/work_outcome.rs"]
mod work_outcome;

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn failed_pending_route_keeps_the_current_route_available_for_next_generation() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(SeatModelRouteGateProvider {
        started: started.clone(),
        release: release.clone(),
    });
    let runtime = test_runtime_with(root.path(), provider);
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let initial_source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"host route registry v1"),
    );
    let current_route = RouteId::from("scripted-route");
    let pending_route = RouteId::from("route-b");
    let mut route_b = runtime
        .inner
        .route_registry
        .read()
        .unwrap()
        .routes
        .get(&current_route)
        .unwrap()
        .clone();
    route_b.id = pending_route.clone();
    runtime
        .inner
        .route_registry
        .write()
        .unwrap()
        .routes
        .insert(pending_route.clone(), route_b);
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(current_route.clone()),
            route_source: Some(initial_source.clone()),
            configured_routes: vec![current_route.clone(), pending_route.clone()],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let generate = |run, attempt, prompt: &'static str| {
        let runtime = runtime.clone();
        async move {
            runtime
                .generate_with_seat_model_selection(
                    run,
                    attempt,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    seat,
                    vec![Message::new(
                        MessageId::new(),
                        Role::User,
                        vec![ContentBlock::Text {
                            text: prompt.to_owned(),
                        }],
                    )],
                    Some(32),
                    None,
                )
                .await
        }
    };
    let active_generation = tokio::spawn(generate(
        RunId::new(),
        AttemptId::new(),
        "hold the current route",
    ));
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("the active generation should start");

    let pending_target = SeatModelTarget::Explicit(
        SeatModelRoute::new(pending_route.as_str(), initial_source).unwrap(),
    );
    let pending = runtime
        .request_seat_model_change(CommandId::new(), project, seat, 0, pending_target.clone())
        .await
        .unwrap();
    assert_eq!(pending.outcome, Some(SeatModelSelectionOutcome::Pending));
    let current_source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"host route registry v2"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(current_route.clone()),
            route_source: Some(current_source.clone()),
            configured_routes: vec![current_route.clone()],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    release.notify_one();
    active_generation.await.unwrap().unwrap();
    assert!(matches!(
        generate(
            RunId::new(),
            AttemptId::new(),
            "reject the unavailable route"
        )
        .await,
        Err(RuntimeError::SeatModelRouteUnavailable)
    ));
    let failed = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(failed.selection.current, SeatModelTarget::HostDefault);
    assert_eq!(failed.selection.pending, Some(pending_target));
    assert_eq!(
        failed.selection.outcome,
        Some(SeatModelSelectionOutcome::Failed)
    );

    let run = RunId::new();
    let attempt = AttemptId::new();
    let next_generation = tokio::spawn(generate(run, attempt, "use the current route"));
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("the next generation should start on the current route");
    let snapshot = runtime
        .store_call(move |store| store.generation_retry_snapshot(project, run, attempt))
        .await
        .unwrap();
    let admitted = snapshot.latest_attempt.unwrap();
    assert_eq!(admitted.route.route, current_route.as_str());
    assert_eq!(admitted.route.source_revision, current_source);
    release.notify_one();
    next_generation.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

struct SeatModelRouteGateProvider {
    started: Arc<Notify>,
    release: Arc<Notify>,
}

impl Provider for SeatModelRouteGateProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        let release = self.release.clone();
        Box::pin(async move {
            started.notify_one();
            let events = stream::once(async move {
                release.notified().await;
                Ok(ProviderEvent::Completed)
            });
            Ok(Box::pin(events) as ProviderStream)
        })
    }
}

struct ScriptedProvider {
    calls: Option<Arc<AtomicUsize>>,
}

struct ConfigurableToolProvider {
    calls: Arc<AtomicUsize>,
    saw_tool_result: Arc<AtomicBool>,
    tool_name: &'static str,
    arguments: serde_json::Value,
    fragment: String,
}

struct ProjectReadThenEditProvider {
    calls: Arc<AtomicUsize>,
    saw_read_result: Arc<AtomicBool>,
    change_file_before_edit: Option<std::path::PathBuf>,
    saw_changed_file_error: Arc<AtomicBool>,
    large_page_edit: bool,
}

struct PromptCaptureProvider {
    requests: Arc<Mutex<Vec<Vec<Message>>>>,
}

struct StopContinuationProvider {
    calls: Arc<AtomicUsize>,
    saw_reason: Arc<AtomicBool>,
}

struct DuplicateNativeIdProvider {
    calls: Arc<AtomicUsize>,
}

impl Provider for DuplicateNativeIdProvider {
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
        Box::pin(async {
            let native_id = ProviderCallId::new("same-native-call").unwrap();
            let events = (0..2)
                .flat_map(|index| {
                    let native_id = native_id.clone();
                    [
                        Ok(ProviderEvent::ToolCallStarted {
                            index,
                            provider_call_id: native_id.clone(),
                            name: "echo".into(),
                        }),
                        Ok(ProviderEvent::ToolCallComplete {
                            index,
                            provider_call_id: native_id,
                            name: "echo".into(),
                            arguments: serde_json::json!({"text": "hello"}),
                        }),
                    ]
                })
                .chain([Ok(ProviderEvent::Completed)])
                .collect::<Vec<Result<ProviderEvent, ProviderError>>>();
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
    }
}

fn project_read_page_version(request: &ProviderRequest) -> Option<String> {
    request
        .messages()
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                hull_core::ToolOutcome::Success { content } => Some(content),
                _ => None,
            },
            _ => None,
        })
        .flat_map(|content| content.iter())
        .filter_map(|block| match block {
            ContentBlock::Text { text } => serde_json::from_str::<serde_json::Value>(text).ok(),
            _ => None,
        })
        .find_map(|page| {
            page.get("version")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
}

fn project_read_result_matches(request: &ProviderRequest, expected: &str) -> bool {
    request
        .messages()
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                hull_core::ToolOutcome::Success { content } => Some(content),
                _ => None,
            },
            _ => None,
        })
        .flat_map(|content| content.iter())
        .any(|block| match block {
            ContentBlock::Text { text } if expected == "page" => {
                serde_json::from_str::<serde_json::Value>(text)
                    .ok()
                    .and_then(|page| page.get("text")?.as_str().map(str::to_owned))
                    .is_some_and(|text| text.starts_with("needle\n"))
            }
            ContentBlock::Text { text } => text == expected,
            _ => false,
        })
}

fn project_tool_error_matches(request: &ProviderRequest, expected: &str) -> bool {
    request
        .messages()
        .iter()
        .flat_map(Message::content)
        .any(|block| match block {
            ContentBlock::ToolResult(result) => matches!(
                result.outcome(),
                hull_core::ToolOutcome::Error { code, .. } if code == expected
            ),
            _ => false,
        })
}

impl Provider for ProjectReadThenEditProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        let saw_read_result = self.saw_read_result.clone();
        let change_file_before_edit = self.change_file_before_edit.clone();
        let saw_changed_file_error = self.saw_changed_file_error.clone();
        let large_page_edit = self.large_page_edit;
        Box::pin(async move {
            let page_version = if invocation == 1 && large_page_edit {
                project_read_page_version(&request).ok_or(ProviderError::Transient)?
            } else {
                String::new()
            };
            if invocation == 1 {
                let expected = if large_page_edit { "page" } else { "before" };
                let read_was_returned = project_read_result_matches(&request, expected);
                saw_read_result.store(read_was_returned, Ordering::SeqCst);
                if let Some(path) = change_file_before_edit {
                    std::fs::write(path, "external change")
                        .map_err(|_| ProviderError::Transient)?;
                }
            }
            if invocation == 2 {
                let changed_error = project_tool_error_matches(&request, "file_changed");
                saw_changed_file_error.store(changed_error, Ordering::SeqCst);
            }
            if invocation >= 2 {
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("done".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }
            let (name, arguments) = if invocation == 0 {
                ("project.read_file", serde_json::json!({"path":"notes.txt"}))
            } else if large_page_edit {
                (
                    "project.edit",
                    serde_json::json!({
                        "path":"notes.txt",
                        "old_string":"needle",
                        "new_string":"changed",
                        "offset":0,
                        "version":page_version,
                    }),
                )
            } else {
                (
                    "project.edit",
                    serde_json::json!({"path":"notes.txt","old_string":"before","new_string":"after"}),
                )
            };
            let provider_call_id = ProviderCallId::new(format!("project-file-call-{invocation}"))
                .map_err(|_| ProviderError::Transient)?;
            let fragment =
                serde_json::to_string(&arguments).map_err(|_| ProviderError::Transient)?;
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: name.into(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name: name.into(),
                    arguments,
                }),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl Provider for ConfigurableToolProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let calls = self.calls.clone();
        let saw_tool_result = self.saw_tool_result.clone();
        let arguments = self.arguments.clone();
        let fragment = self.fragment.clone();
        Box::pin(async move {
            let invocation = calls.fetch_add(1, Ordering::SeqCst);
            if invocation > 0 {
                saw_tool_result.store(
                    request.messages().iter().any(|message| {
                        message
                            .content()
                            .iter()
                            .any(|block| matches!(block, ContentBlock::ToolResult(_)))
                    }),
                    Ordering::SeqCst,
                );
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("done".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }
            let provider_call_id = ProviderCallId::new("file-call-1").unwrap();
            let Some(name) = request
                .tools()
                .iter()
                .find(|tool| tool.name == self.tool_name)
                .map(|tool| tool.name.clone())
            else {
                return Err(ProviderError::Transient);
            };
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: name.clone(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name,
                    arguments,
                }),
                Ok(ProviderEvent::Usage(TokenUsage {
                    input: 5,
                    output: 2,
                    cache_read: Some(0),
                    cache_write: Some(0),
                    cache_write_details: None,
                })),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

struct EchoTool {
    schema: ToolSchema,
    calls: Arc<AtomicUsize>,
}

struct CancelledTool {
    schema: ToolSchema,
}

impl RuntimeTool for EchoTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        _context: ToolExecutionContext,
        call: ToolCall,
        _cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let value = call.arguments()["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        Box::pin(async move {
            Ok(ToolOutcome::Success {
                content: vec![ContentBlock::Text { text: value }],
            })
        })
    }
}

impl RuntimeTool for CancelledTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        _context: ToolExecutionContext,
        _call: ToolCall,
        _cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async { Ok(ToolOutcome::Cancelled) })
    }
}

struct FailingProvider;

impl Provider for FailingProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async {
            Ok(Box::pin(stream::iter(vec![Err(ProviderError::Transient)])) as ProviderStream)
        })
    }
}

struct IncompleteProvider;

impl Provider for IncompleteProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::Usage(TokenUsage {
                    input: 7,
                    output: 3,
                    cache_read: Some(0),
                    cache_write: Some(0),
                    cache_write_details: None,
                })),
                Ok(ProviderEvent::Incomplete),
            ])) as ProviderStream)
        })
    }
}

pub(crate) fn test_runtime(root: &Path) -> Runtime {
    test_runtime_with(root, Arc::new(ScriptedProvider { calls: None }))
}

fn test_runtime_with(root: &Path, adapter: Arc<dyn Provider>) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let (route, provider) = test_route_and_provider(adapter, false);
    Runtime::new(store, root.join("artifacts"), vec![route], vec![provider]).unwrap()
}

fn test_runtime_with_tools(
    root: &Path,
    adapter: Arc<dyn Provider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let (route, provider) = test_route_and_provider(adapter, true);
    Runtime::new_with_tools(
        store,
        root.join("artifacts"),
        vec![route],
        vec![provider],
        tools,
    )
    .unwrap()
}

async fn test_runtime_with_hooks(
    root: &Path,
    project_root: &Path,
    user_data_dir: &Path,
    adapter: Arc<dyn Provider>,
) -> Runtime {
    test_runtime_with_hooks_and_tools(root, project_root, user_data_dir, adapter, Vec::new()).await
}

async fn test_runtime_with_hooks_and_tools(
    root: &Path,
    project_root: &Path,
    user_data_dir: &Path,
    adapter: Arc<dyn Provider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let (route, provider) = test_route_and_provider(adapter, !tools.is_empty());
    Runtime::new_with_mcp_servers_and_hooks(
        store,
        root.join("artifacts"),
        vec![route],
        vec![provider],
        tools,
        Vec::new(),
        Some(crate::hooks::HookConfigPaths {
            user_data_dir: user_data_dir.to_path_buf(),
            project_root: project_root.to_path_buf(),
        }),
    )
    .await
    .unwrap()
}

fn test_route_and_provider(
    adapter: Arc<dyn Provider>,
    tool_calls_available: bool,
) -> (Route, ProviderRegistration) {
    let provider_id = ProviderId::from("scripted");
    let available = if tool_calls_available {
        BTreeSet::from([Capability::Streaming, Capability::ToolCalls])
    } else {
        BTreeSet::from([Capability::Streaming])
    };
    let route = Route::new(
        RouteId::from("scripted-route"),
        provider_id.clone(),
        "https://example.invalid",
        "test-model",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: available.into(),
        },
    );
    let provider = ProviderRegistration {
        id: provider_id,
        name: "scripted".to_owned(),
        adapter,
    };
    (route, provider)
}

async fn create_test_seat(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "fixture seat".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
}

async fn create_project_and_task(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "fixture".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "generate".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
}

#[allow(clippy::too_many_arguments)]
fn generate_command(
    command_id: CommandId,
    run: RunId,
    attempt: AttemptId,
    task: TaskId,
    scope: Scope,
    owner: SeatId,
    message_id: MessageId,
    message: &str,
    max_output_tokens: Option<u32>,
) -> RuntimeCommand {
    RuntimeCommand::Generate {
        command_id,
        run,
        attempt,
        task,
        scope,
        owner,
        route: RouteId::from("scripted-route"),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"route"),
        ),
        messages: vec![Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: message.to_owned(),
            }],
        )],
        effort: None,
        max_output_tokens,
    }
}
