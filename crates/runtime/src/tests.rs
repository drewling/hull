use super::*;
use crate::testing::{
    RecordedRequest, ScriptedProvider, Turn, text_turn, tool_calls_turn, tool_turn, with_usage,
};
use futures_util::stream;
use hull_core::{ContentHash, MessageId, ProviderCallId, Role, ToolOutcome, ToolSchema};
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
mod dismissals;
mod file_claims;
mod generation_routes;
mod hooks_acceptance;
mod host_delayed_triage;
mod host_run_owner;
mod instructions;
mod mcp_executor;
mod messaging;
mod portable_project_generation;
mod project_file_tools;
mod relative_paths;
mod routine_cancellation;
mod sender_frame_replay;
mod side_reply;
mod skill_mentions;
mod tool_effects;
mod transcript_paging;
mod work_cancellation;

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
                    wire_name: name.into(),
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

/// Checks `condition` every 10 ms until it holds; the deadline names a missing signal instead of
/// hanging the test.
#[expect(
    clippy::disallowed_methods,
    reason = "Settled store state has no in-process signal; this is the single bounded polling helper."
)]
pub(crate) async fn eventually<F: std::future::Future<Output = bool>>(
    what: &str,
    mut condition: impl FnMut() -> F,
) {
    let wait = async {
        while !condition().await {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(10), wait)
            .await
            .is_ok(),
        "{what}"
    );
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

pub(crate) fn test_runtime_with_tools(
    root: &Path,
    adapter: Arc<dyn Provider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    test_runtime_with_model(root, "test-model", adapter, tools)
}

pub(crate) fn test_runtime_with_model(
    root: &Path,
    model: &str,
    adapter: Arc<dyn Provider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let (mut route, provider) = test_route_and_provider(adapter);
    route.model = model.into();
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
    let model = "test-model";
    test_runtime_with_hooks_and_model(root, project_root, user_data_dir, model, adapter, tools)
        .await
}

async fn test_runtime_with_hooks_and_model(
    root: &Path,
    project_root: &Path,
    user_data_dir: &Path,
    model: &str,
    adapter: Arc<dyn Provider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let (mut route, provider) = test_route_and_provider(adapter);
    route.model = model.into();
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
    reason = "Tests supply the run and work identities, prompt and token limit."
)]
async fn run_task(
    runtime: &Runtime,
    run: RunId,
    project: ProjectId,
    task: TaskId,
    owner: SeatId,
    message: &str,
    max_output_tokens: u32,
) -> Result<(), RuntimeError> {
    runtime
        .generate(
            owner,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: Some(max_output_tokens),
            },
            vec![Message::from_text(Role::User, message.to_owned())],
            None,
        )
        .await
}
