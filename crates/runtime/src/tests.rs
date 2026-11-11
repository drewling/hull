use super::*;
use crate::testing::{
    RecordedRequest, ScriptedProvider, Turn, text_turn, tool_calls_turn, tool_turn, with_usage,
};
use futures_util::stream;
use hull_core::{
    ContentHash, MessageId, ProjectRelativePath, ProviderCallId, Role, SourceRevision, ToolOutcome,
    ToolSchema,
};
use hull_providers::{ProviderFuture, ProviderId, RouteId};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize},
};

fn write_hook_config(directory: &std::path::Path, config: &serde_json::Value) {
    std::fs::write(
        directory.join("hooks.json"),
        serde_json::to_vec(config).unwrap(),
    )
    .unwrap();
}

mod context_compaction_runtime;
mod generation_routes;
mod hooks_acceptance;
mod messaging;
mod project_file_tools;
mod routine_cancellation;
mod tool_effects;
mod work_outcome;

#[tokio::test]
async fn cancel_waits_for_partial_transcript_and_terminal_state() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![vec![
            Ok(ProviderEvent::TextDelta("partial answer".into())),
            Ok(ProviderEvent::Completed),
        ]])
        .with_gate(started.clone(), release),
    );
    let runtime = test_runtime_with(root.path(), provider);
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let mut provisional = runtime.subscribe_provisional();
    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            generate_command(
                &runtime,
                CommandId::new(),
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "answer before cancellation",
                Some(32),
            )
            .await
        })
    };

    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("provider stream should start");
    let output = tokio::time::timeout(std::time::Duration::from_secs(5), provisional.recv())
        .await
        .expect("partial output should be published")
        .unwrap();
    assert_eq!(output.text, "partial answer");

    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        runtime.cancel(CommandId::new(), run),
    )
    .await
    .expect("cancel should wait only until run finalization")
    .unwrap();
    assert!(generation.await.unwrap().is_err());
    assert_eq!(
        runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .unwrap()
            .state,
        hull_core::RunState::Cancelled
    );
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message
            .content()
            .iter()
            .any(|block| matches!(block, ContentBlock::Text { text } if text == "partial answer"))
    }));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert_eq!(
        events
            .events
            .iter()
            .filter(|event| matches!(
                event.event,
                hull_core::DomainEvent::RunTransitioned {
                    run: event_run,
                    state: hull_core::RunState::Cancelled,
                    ..
                } if event_run == run
            ))
            .count(),
        1
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancel_reports_when_terminal_state_cannot_be_saved() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![vec![Ok(ProviderEvent::Completed)]])
            .with_gate(started.clone(), Arc::new(Notify::new())),
    );
    let runtime = test_runtime_with(root.path(), provider);
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let generation_runtime = runtime.clone();
    let generation = tokio::spawn(async move {
        generate_command(
            &generation_runtime,
            CommandId::new(),
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "cancel this turn",
            Some(32),
        )
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let store = runtime.inner.store.lock().unwrap().take().unwrap();
    let result = runtime.cancel(CommandId::new(), run).await;
    assert!(matches!(result, Err(RuntimeError::StoreWorkerFailed)));
    assert!(generation.await.unwrap().is_err());
    *runtime.inner.store.lock().unwrap() = Some(store);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[expect(
    clippy::too_many_lines,
    reason = "The regression covers a failed route change and the next generation together."
)]
#[tokio::test]
async fn failed_pending_route_keeps_the_current_route_available_for_next_generation() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![vec![Ok(ProviderEvent::Completed)]])
            .with_gate(started.clone(), release.clone()),
    );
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

    let generate = |run, prompt: &'static str| {
        let runtime = runtime.clone();
        async move {
            runtime
                .generate_with_seat_model_selection(
                    run,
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
    let active_generation = tokio::spawn(generate(RunId::new(), "hold the current route"));
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("the active generation should start");

    let pending_target =
        SeatModelTarget::Explicit(SeatModelRoute::new(pending_route.as_str()).unwrap());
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

    runtime
        .inner
        .route_registry
        .write()
        .unwrap()
        .routes
        .remove(&pending_route);

    release.notify_one();
    active_generation.await.unwrap().unwrap();
    assert!(matches!(
        generate(RunId::new(), "reject the unavailable route").await,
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
    let next_generation = tokio::spawn(generate(run, "use the current route"));
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("the next generation should start on the current route");
    let admitted = runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(admitted.route_id, current_route.as_str());
    release.notify_one();
    next_generation.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

// Bespoke: builds each edit from the previous tool result and changes the file between turns.
struct ProjectReadThenEditProvider {
    calls: Arc<AtomicUsize>,
    saw_read_result: Arc<AtomicBool>,
    change_file_before_edit: Option<std::path::PathBuf>,
    saw_changed_file_error: Arc<AtomicBool>,
    large_page_edit: bool,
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

pub(crate) fn durable_answer() -> Turn {
    with_usage(
        vec![
            Ok(ProviderEvent::TextDelta("durable answer".into())),
            Ok(ProviderEvent::Completed),
        ],
        4,
        2,
    )
}

/// A provider that proposes one tool call, then answers "done" once it sees the result.
fn tool_then_done(name: &str, arguments: serde_json::Value) -> Arc<ScriptedProvider> {
    Arc::new(ScriptedProvider::new(vec![
        with_usage(tool_turn("file-call-1", name, arguments), 5, 2),
        text_turn("done"),
    ]))
}

fn has_tool_result(request: &RecordedRequest) -> bool {
    request
        .messages
        .iter()
        .flat_map(Message::content)
        .any(|block| matches!(block, ContentBlock::ToolResult(_)))
}

pub(crate) fn test_runtime(root: &Path) -> Runtime {
    test_runtime_with(
        root,
        Arc::new(ScriptedProvider::new(vec![durable_answer()])),
    )
}

fn test_runtime_with(root: &Path, adapter: Arc<dyn Provider>) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let (route, provider) = test_route_and_provider(adapter);
    Runtime::new(store, root.join("artifacts"), vec![route], vec![provider]).unwrap()
}

fn test_runtime_with_tools(
    root: &Path,
    adapter: Arc<dyn Provider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let (route, provider) = test_route_and_provider(adapter);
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
    let (route, provider) = test_route_and_provider(adapter);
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

fn test_route_and_provider(adapter: Arc<dyn Provider>) -> (Route, ProviderRegistration) {
    let provider_id = ProviderId::from("scripted");
    let route = Route::new(
        RouteId::from("scripted-route"),
        provider_id.clone(),
        "https://example.invalid",
        "test-model",
        None,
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
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "fixture seat".into(),
            "worker".into(),
        )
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
        .create_project(
            CommandId::new(),
            project,
            "fixture".into(),
            std::env::temp_dir(),
        )
        .await
        .unwrap();
    create_test_seat(runtime, project, seat).await;
    runtime
        .create_task(
            CommandId::new(),
            project,
            task,
            "generate".into(),
            QueueItemId::new(),
            seat,
        )
        .await
        .unwrap();
}

#[expect(
    clippy::too_many_arguments,
    reason = "The test generation needs the runtime, run, task, scope, owner, message, and route."
)]
async fn generate_command(
    runtime: &Runtime,
    command_id: CommandId,
    run: RunId,
    task: TaskId,
    scope: Scope,
    owner: SeatId,
    message_id: MessageId,
    message: &str,
    max_output_tokens: Option<u32>,
) -> Result<(), RuntimeError> {
    runtime
        .generate(
            command_id,
            owner,
            crate::SeatMessageExecution {
                run,
                work: Some((scope, task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens,
            },
            vec![Message::new(
                message_id,
                Role::User,
                vec![ContentBlock::Text {
                    text: message.to_owned(),
                }],
            )],
            None,
        )
        .await
}
