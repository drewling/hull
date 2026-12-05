use super::*;
use crate::testing::{
    RecordedRequest, ScriptedProvider, Turn, text_turn, tool_calls_turn, tool_turn, with_usage,
};
use futures_util::stream;
use hull_core::{
    ContentHash, MessageId, ProjectRelativePath, ProviderCallId, Role, ToolOutcome, ToolSchema,
};
use hull_providers::{ProviderFuture, ProviderId, RouteId};
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

impl Runtime {
    /// Test accessor: the persisted messages of one run, oldest first.
    pub(super) async fn load_transcript_history(
        &self,
        run: RunId,
    ) -> Result<Vec<Message>, RuntimeError> {
        let records = self
            .store_call(move |store| store.transcripts_for_run(run))
            .await?;
        Ok(records.into_iter().map(|record| record.message).collect())
    }
}

fn write_hook_config(directory: &std::path::Path, config: &serde_json::Value) {
    std::fs::write(
        directory.join("hooks.json"),
        serde_json::to_vec(config).unwrap(),
    )
    .unwrap();
}

mod context_compaction_runtime;
mod context_usage;
mod generation_routes;
mod hooks_acceptance;
mod host_delayed_triage;
mod host_run_owner;
mod messaging;
mod pinned_work_input;
mod portable_project_generation;
mod project_file_tools;
mod routine_cancellation;
mod sender_frame_replay;
mod tool_effects;
mod transcript_paging;
mod work_outcome;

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

    let pending_target = SeatModelRoute::new(pending_route.as_str()).unwrap();
    let revision = runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap()
        .selection
        .revision;
    let pending = runtime
        .request_seat_model_change(project, seat, revision, pending_target.clone())
        .await
        .unwrap();
    assert_eq!(pending.pending, Some(pending_target.clone()));
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(current_route.clone()),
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
    assert_eq!(
        failed.selection.current,
        Some(SeatModelRoute::new(current_route.as_str()).unwrap())
    );
    assert_eq!(failed.selection.pending, Some(pending_target));
    assert!(failed.selection.pending_failed);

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

#[tokio::test]
async fn catalog_model_change_admitted_before_drain_finishes_selection() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(root.path(), Arc::new(ScriptedProvider::new(vec![])));
    std::fs::write(root.path().join("provider-routes.json"), r#"{"default_route":"base","routes":[{"id":"base","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6-luna"}]}"#).unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    let request = crate::CatalogModelRequest {
        project: Some(project),
        seat,
        expected_revision: 0,
        source_route: RouteId::from("base"),
        model: "chosen-model".to_owned(),
    };
    let (locked, ready) = std::sync::mpsc::sync_channel(0);
    let (release, released) = std::sync::mpsc::sync_channel(0);
    let inner = runtime.inner.clone();
    let holder = std::thread::spawn(move || {
        let _guard = inner.provider_config_writes.lock().unwrap();
        locked.send(()).unwrap();
        released.recv().unwrap();
    });
    ready.recv().unwrap();
    let change = runtime.request_catalog_model_change(root.path(), request);
    tokio::pin!(change);
    assert!(futures_util::poll!(change.as_mut()).is_pending());
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    release.send(()).unwrap();
    holder.join().unwrap();
    let selection = change.await.unwrap();
    assert!(selection.current.is_some());
    shutdown.await.unwrap();
    let store = hull_store::Store::open(root.path().join("store.sqlite")).unwrap();
    assert_eq!(
        store.seat_model_selection(project, seat).unwrap().current,
        selection.current
    );
}

// Bespoke: builds each edit from the previous tool result and changes the file between turns.
struct ProjectReadThenEditProvider {
    calls: Arc<AtomicUsize>,
    path: Option<String>,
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
        let tool_path = self.path.clone().unwrap_or_else(|| "notes.txt".to_owned());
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
                (
                    "project.read_file",
                    serde_json::json!({"path":tool_path.clone()}),
                )
            } else if large_page_edit {
                (
                    "project.edit",
                    serde_json::json!({
                        "path":tool_path.clone(),
                        "old_string":"needle",
                        "new_string":"changed",
                        "offset":0,
                        "version":page_version,
                    }),
                )
            } else {
                (
                    "project.edit",
                    serde_json::json!({"path":tool_path,"old_string":"before","new_string":"after"}),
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

#[tokio::test]
async fn built_in_tool_catalog_includes_host_and_project_tools_without_duplicates() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let names = runtime.builtin_tool_names().await.unwrap();
    for name in [
        "list_projects",
        "project.read_file",
        "project.create_routine",
        "todo",
        "project.ask_user",
    ] {
        assert!(
            names.iter().any(|candidate| candidate == name),
            "missing {name}"
        );
    }
    assert!(!names.iter().any(|name| name == "github_skill_install"));
    assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
}

#[tokio::test]
async fn malformed_optional_skill_setting_does_not_hide_other_builtin_tools() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    std::fs::write(root.path().join("github-skill-agent-install.json"), b"{").unwrap();
    let names = runtime.builtin_tool_names().await.unwrap();
    assert!(names.iter().any(|name| name == "project.read_file"));
    assert!(names.iter().any(|name| name == "todo"));
    assert!(!names.iter().any(|name| name == "github_skill_install"));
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
        None,
        vec![route],
        vec![provider],
        tools,
        None,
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

pub(crate) mod canonical_tempfile {
    pub(crate) fn tempdir() -> std::io::Result<tempfile::TempDir> {
        tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir())?)
    }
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
    let environment = crate::capture_login_shell_environment(
        Path::new("/bin/sh"),
        vec![("HOME".into(), root.as_os_str().to_owned())],
        CancellationToken::new(),
    )
    .await
    .unwrap();
    Runtime::new_with_mcp_servers_and_hooks(
        store,
        root.join("artifacts"),
        None,
        vec![route],
        vec![provider],
        tools,
        Vec::new(),
        Some(crate::hooks::HookConfigPaths {
            user_data_dir: user_data_dir.to_path_buf(),
            user_root: environment.user_root.clone(),
            scope: crate::hooks::HookScope::Project {
                root: std::fs::canonicalize(project_root).unwrap(),
            },
        }),
        Some(environment),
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
        .create_seat(project, seat, "fixture seat".into(), "worker".into())
        .await
        .unwrap();
}

pub(crate) async fn create_project_and_task(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) {
    let project_root = runtime
        .inner
        .artifact_root
        .join("test-projects")
        .join(project.to_string());
    std::fs::create_dir_all(&project_root).unwrap();
    runtime
        .create_project(project, "fixture".into(), project_root)
        .await
        .unwrap();
    create_test_seat(runtime, project, seat).await;
    runtime
        .create_task(project, task, "generate".into(), seat)
        .await
        .unwrap();
}

#[expect(
    clippy::too_many_arguments,
    reason = "The test generation needs the runtime, run, task, scope, owner, message, and route."
)]
async fn generate_command(
    runtime: &Runtime,
    _command_id: CommandId,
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

#[test]
fn command_failure_rejects_an_answer_only_for_a_direct_revision_conflict() {
    use hull_store::CommandErrorKind;

    let revision = StoreError::Command(CommandErrorKind::RevisionConflict);
    assert_eq!(
        RuntimeError::from_store(revision).answer_rejection(),
        Some(crate::AnswerRejection::QuestionChanged)
    );
    let wrapped = StoreError::caused(
        StoreError::Command(CommandErrorKind::RevisionConflict),
        std::io::Error::other("wrapped store failure"),
    );
    assert!(
        RuntimeError::from_store(wrapped)
            .answer_rejection()
            .is_none()
    );
    let payload = StoreError::Command(CommandErrorKind::PayloadConflict);
    assert!(
        RuntimeError::from_store(payload)
            .answer_rejection()
            .is_none()
    );
}

#[test]
fn wake_store_kinds_are_direct_only_but_diagnostic_kinds_follow_causes() {
    for (direct, wrapped, expected) in [
        (
            StoreError::Run(hull_store::RunErrorKind::OwnerBusy),
            StoreError::caused(
                StoreError::Run(hull_store::RunErrorKind::OwnerBusy),
                std::io::Error::other("wrapped owner busy"),
            ),
            RuntimeStoreErrorKind::OwnerBusy,
        ),
        (
            StoreError::Run(hull_store::RunErrorKind::WakeNotEligible),
            StoreError::caused(
                StoreError::Run(hull_store::RunErrorKind::WakeNotEligible),
                std::io::Error::other("wrapped wake state"),
            ),
            RuntimeStoreErrorKind::WakeNotEligible,
        ),
        (
            StoreError::Work(hull_store::WorkErrorKind::Blocked),
            StoreError::caused(
                StoreError::Work(hull_store::WorkErrorKind::Blocked),
                std::io::Error::other("wrapped blocked work"),
            ),
            RuntimeStoreErrorKind::WorkBlocked,
        ),
    ] {
        assert_eq!(
            RuntimeError::from_store(direct).store_error_kind(),
            Some(expected)
        );
        assert_eq!(
            RuntimeError::from_store(wrapped).store_error_kind(),
            Some(RuntimeStoreErrorKind::Other)
        );
    }

    let direct_filesystem = RuntimeError::from_store(StoreError::Persistence(
        hull_store::PersistenceError::Io(std::io::Error::other("direct")),
    ));
    let wrapped_filesystem = RuntimeError::from_store(StoreError::caused(
        StoreError::Persistence(hull_store::PersistenceError::Io(std::io::Error::other(
            "context",
        ))),
        std::io::Error::other("outer source"),
    ));
    assert_eq!(
        direct_filesystem.store_error_kind(),
        Some(RuntimeStoreErrorKind::Filesystem)
    );
    assert_eq!(
        wrapped_filesystem.store_error_kind(),
        Some(RuntimeStoreErrorKind::Filesystem)
    );
    assert!(
        RuntimeError::from_store(StoreError::Project(hull_store::ProjectErrorKind::Archived))
            .is_project_archived()
    );
    assert!(
        !RuntimeError::from_store(StoreError::caused(
            StoreError::Project(hull_store::ProjectErrorKind::Archived),
            std::io::Error::other("wrapped archived project"),
        ))
        .is_project_archived()
    );
}

#[test]
fn wrapped_invalid_answer_keeps_generic_store_diagnostic() {
    let error = RuntimeError::from_store(StoreError::caused(
        StoreError::Decision(hull_store::DecisionErrorKind::InvalidPayload),
        std::io::Error::other("sensitive-path-sentinel"),
    ));
    assert_eq!(
        error.answer_rejection(),
        Some(AnswerRejection::InvalidAnswer)
    );
    assert_eq!(error.store_error_kind(), Some(RuntimeStoreErrorKind::Other));
}

#[test]
fn runtime_store_error_kind_distinguishes_cursor_and_revision_failures() {
    let invalid =
        RuntimeError::from_store(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor));
    let wrapped = RuntimeError::from_store(StoreError::caused(
        StoreError::Read(hull_store::ReadErrorKind::InvalidCursor),
        std::io::Error::other("cursor context"),
    ));
    let revision = RuntimeError::from_store(StoreError::Command(
        hull_store::CommandErrorKind::RevisionConflict,
    ));
    assert_eq!(
        wrapped.store_error_kind(),
        Some(RuntimeStoreErrorKind::InvalidContinuationCursor)
    );
    assert_eq!(
        invalid.store_error_kind(),
        Some(RuntimeStoreErrorKind::InvalidContinuationCursor)
    );
    assert_eq!(
        revision.store_error_kind(),
        Some(RuntimeStoreErrorKind::RevisionConflict)
    );
}

#[test]
fn answer_rejection_distinguishes_decision_payload_from_state_and_wrapped_failures() {
    use hull_store::DecisionErrorKind::{
        BlockerChanged, InvalidPayload, InvalidState, NotAuthorized, NotFound,
    };

    for (kind, expected) in [
        (NotFound, Some(AnswerRejection::QuestionUnavailable)),
        (NotAuthorized, Some(AnswerRejection::NotAuthorized)),
        (BlockerChanged, Some(AnswerRejection::BlockerChanged)),
        (InvalidPayload, Some(AnswerRejection::InvalidAnswer)),
        (InvalidState, None),
    ] {
        assert_eq!(
            RuntimeError::from_store(StoreError::Decision(kind)).answer_rejection(),
            expected
        );
        let wrapped = StoreError::caused(
            StoreError::Decision(kind),
            std::io::Error::other("wrapped store failure"),
        );
        let wrapped_expected = if kind == InvalidPayload {
            expected
        } else {
            None
        };
        assert_eq!(
            RuntimeError::from_store(wrapped).answer_rejection(),
            wrapped_expected
        );
    }
    assert_eq!(
        RuntimeError::from_store(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
        .answer_rejection(),
        Some(AnswerRejection::QuestionChanged)
    );
    for error in [
        StoreError::Command(hull_store::CommandErrorKind::RevisionConflict),
        StoreError::Command(hull_store::CommandErrorKind::PayloadConflict),
        StoreError::Persistence(hull_store::PersistenceError::Poisoned),
    ] {
        let wrapped = StoreError::caused(error, std::io::Error::other("wrapped store failure"));
        assert_eq!(RuntimeError::from_store(wrapped).answer_rejection(), None);
    }
    assert_eq!(RuntimeError::ShuttingDown.answer_rejection(), None);
    assert_eq!(RuntimeError::StoreWorkerFailed.answer_rejection(), None);
}
