use hull_core::{
    AttemptId, ContentHash, MessageId, ProjectId, RunContext, ToolCall, ToolOutcome, ToolSchema,
};
use hull_mcp::McpSession;
use hull_providers::{Provider, ProviderError, ProviderSearchResult, Route};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

mod away_decision;
mod chat_history;
pub use chat_history::{ChatHistoryMatch, ChatHistoryPage};
pub(crate) mod code_mode;
pub(crate) mod host;
mod mcp;
pub(crate) mod mcp_servers;
pub(crate) mod messaging;
mod project;
pub(crate) mod routine;
pub(crate) mod skill_install;
pub(crate) mod work_outcome;

pub(crate) use mcp::{
    ConnectedMcpServer, SIGN_IN_NEEDED, close_logged, connect_mcp_servers, connect_with_timeout,
};
pub use mcp::{McpServerFailure, McpServerRegistration, McpTransportConfig};

/// Builds the host-authorized tool set shared by app and CLI Runtime instances.
///
/// Project tools are bound to the supplied project root. `data_dir` remains in the signature for
/// host API compatibility.
#[must_use]
pub fn host_tool_registrations(
    project: ProjectId,
    project_root: &Path,
    data_dir: &Path,
) -> Vec<ToolRegistration> {
    host_tool_registrations_with_user_root(
        project,
        project_root,
        data_dir,
        std::env::var_os("HOME").map(PathBuf::from),
        [None, None],
    )
}

pub(crate) fn host_tool_registrations_with_user_root(
    project: ProjectId,
    project_root: &Path,
    data_dir: &Path,
    user_root: Option<PathBuf>,
    shared_web: [Option<ToolRegistration>; 2],
) -> Vec<ToolRegistration> {
    let [search, fetch] = shared_web;
    let mut tools = vec![
        ToolRegistration::project_shell(project),
        ToolRegistration::project_file_read(project, project_root),
        ToolRegistration::project_file_write(project, project_root),
        search.unwrap_or_else(|| crate::web_search::registration(data_dir)),
        ToolRegistration::project_edit(project, project_root),
        ToolRegistration::project_grep(project, project_root),
        ToolRegistration::project_glob(project, project_root),
        ToolRegistration::project_apply_patch(project, project_root),
        ToolRegistration::project_claim_file(project),
    ];
    tools.push(ToolRegistration::skill_with_scope(Some(project), user_root));
    tools.push(fetch.unwrap_or_else(crate::web_fetch::registration));
    tools.push(ToolRegistration::project_send_message(project));
    tools.push(ToolRegistration::project_list_seats(project));
    tools.push(ToolRegistration::project_list_retained_worktrees(project));
    tools.push(ToolRegistration::project_list_active_work(project));
    tools.push(ToolRegistration::project_read_task_result(project));
    tools.extend([
        ToolRegistration::project_cancel_own_routine(project),
        ToolRegistration::project_cancel_work(project),
        ToolRegistration::project_complete_work(project),
        ToolRegistration::project_create_own_routine(project),
        ToolRegistration::project_create_routine(project),
        ToolRegistration::project_list_missions(project),
        ToolRegistration::project_list_own_routines(project),
        ToolRegistration::project_read_routine_status(project),
        ToolRegistration::project_read_work_outcome(project),
        ToolRegistration::project_rename_pod(project),
        ToolRegistration::project_set_seat_pod(project),
        ToolRegistration::project_set_working_directory(project),
        ToolRegistration::project_update_lead_seat_instructions(project),
    ]);
    tools
}

/// Project tools a call can aim at another project by naming it with `project_id`. Hull chat
/// offers them for any project; dispatch runs the target project's own registration.
pub(crate) fn targetable_tool_schemas() -> [ToolSchema; 11] {
    [
        project_shell_schema(),
        project::project_file_read_schema(),
        project::project_file_write_schema(),
        project::project_edit_schema(),
        project::project_apply_patch_schema(),
        project::project_claim_file_schema(),
        project::project_grep_schema(),
        project::project_glob_schema(),
        project::project_list_missions_schema(),
        project::project_rename_pod_schema(),
        project::project_set_seat_pod_schema(),
    ]
}

/// Project tools that run only in a project seat's own run. Hull chat is offered them too, so
/// Hull chat and every seat share one catalog, and there they report that a project is required.
pub(crate) fn project_run_tool_schemas() -> [ToolSchema; 10] {
    [
        project::project_cancel_own_routine_schema(),
        work_outcome::project_cancel_work_schema(),
        work_outcome::project_complete_work_schema(),
        project::project_create_own_routine_schema(),
        project::project_create_routine_schema(),
        project::project_list_own_routines_schema(),
        project::project_read_routine_status_schema(),
        project::work_outcome::project_read_work_outcome_schema(),
        project::project_set_working_directory_schema(),
        project::project_update_lead_seat_instructions_schema(),
    ]
}

/// Names an MCP server may not use because a Hull tool owns them in some scope.
/// The Hull name of a server's MCP tool.
pub(crate) fn mcp_tool_name(server: &str, tool: &str) -> String {
    format!("mcp__{server}__{tool}")
}

impl crate::Runtime {
    /// Built-in tool names across host and project scopes. Some require a project or settings.
    pub async fn builtin_tool_names(&self) -> Result<Vec<String>, crate::RuntimeError> {
        let skill_install_enabled = match self.github_skill_agent_install_enabled().await {
            Ok(enabled) => enabled,
            Err(error) => {
                tracing::warn!(%error, "GitHub skill install setting unavailable; omitting agent tool");
                false
            }
        };
        // Hull chat is offered every built-in tool, including those that need a project.
        Ok(self
            .scope_tools(None)?
            .into_iter()
            .filter(|(name, tool)| {
                !matches!(tool.backend, ToolBackend::Mcp { .. })
                    && (skill_install_enabled || name != "github_skill_install")
            })
            .map(|(name, _)| name)
            .collect())
    }
}

/// Boxed future for an immutable Runtime-owned tool implementation.
pub type ToolFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ToolOutcome, ToolFailure>> + Send + 'a>>;

pub(crate) fn tool_success(text: String) -> ToolOutcome {
    ToolOutcome::Success {
        content: vec![hull_core::ContentBlock::Text { text }],
    }
}

pub(crate) fn tool_error(code: &str, message: impl Into<String>) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.into(),
    }
}

pub(crate) fn invalid_tool_arguments() -> ToolOutcome {
    tool_error(
        "invalid_tool_arguments",
        "tool arguments are invalid; correct them and try again",
    )
}

pub(crate) fn invalid_tool_arguments_for(
    schema: &hull_core::ToolSchema,
    arguments: &serde_json::Value,
) -> Option<ToolOutcome> {
    crate::tool_schema::tool_arguments_error(&schema.schema, arguments)
        .map(|reason| tool_error("invalid_tool_arguments", reason))
}

pub(crate) fn no_project() -> ToolOutcome {
    tool_error("project_required", "This tool needs a project run.")
}

/// Safe tool execution failure. Runtime deliberately maps it to a generic persisted error.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("tool execution failed")]
pub struct ToolFailure;

/// A host-supplied process registration was not safe to admit.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("bounded process registration is invalid")]
pub struct ToolRegistrationError;

/// Only direct tools can end or yield a turn. Their display text is independent of this result.
pub(crate) enum TurnEffect {
    Assigned {
        task: hull_core::TaskId,
        wait: bool,
        continue_task: Option<hull_core::TaskId>,
    },
    FinalReplyDelivered(String),
    Completed(String),
    Asked(hull_core::DecisionId),
}

/// The durable identities and scope for one authorized tool invocation.
#[derive(Clone)]
pub struct ToolExecutionContext {
    pub(crate) runtime: crate::Runtime,
    pub(crate) project_root: Option<PathBuf>,
    pub(crate) tool_round: u64,
    pub(crate) effect: Arc<std::sync::OnceLock<TurnEffect>>,
    pub(crate) code_mode: Option<Arc<code_mode::CodeModeContext>>,
    pub run: RunContext,
    pub attempt: AttemptId,
    /// Persisted assistant proposal containing this tool call.
    pub assistant_message: MessageId,
}

impl ToolExecutionContext {
    /// The folder relative paths mean in file tools and shell: the seat's working folder in its
    /// own project, else the project's root. Containment and claims use canonical paths.
    pub(crate) async fn resolve_working_folder(
        &self,
        project: ProjectId,
        root: PathBuf,
    ) -> Result<PathBuf, ToolOutcome> {
        if self.run.project() != Some(project) {
            return Ok(root);
        }
        let (_, folder) = self
            .runtime
            .resolved_seat_working_directory(project, self.run.owner)
            .await
            .map_err(|_| {
                tool_error(
                    "working_folder_unavailable",
                    "Your working folder or the project folder is missing. Use absolute paths, or call project.set_working_directory with null to return to the project root.",
                )
            })?;
        Ok(folder)
    }

    /// The base for a file tool call. Absolute paths need no working folder, so they keep working
    /// when it is gone.
    async fn file_working_folder(
        &self,
        project: ProjectId,
        call: &ToolCall,
    ) -> Result<Result<PathBuf, ToolOutcome>, ToolFailure> {
        let root = self.project_root.clone().ok_or(ToolFailure)?;
        if call_paths_are_absolute(call) {
            return Ok(Ok(root));
        }
        Ok(self.resolve_working_folder(project, root).await)
    }

    pub(crate) fn decision_source(&self, call: hull_core::ToolCallId) -> hull_core::DecisionSource {
        hull_core::DecisionSource::ToolCall {
            run: self.run.run,
            attempt: self.attempt,
            assistant_message: self.assistant_message,
            call,
        }
    }
}

/// Route-scoped, one-shot search capability. It exposes no provider credentials or general API.
#[derive(Clone)]
pub struct NativeSearchContext {
    provider: Arc<dyn Provider>,
    route: Route,
    provider_label: &'static str,
    used: Arc<AtomicBool>,
}

impl NativeSearchContext {
    pub(crate) fn new(provider: Arc<dyn Provider>, route: Route) -> Option<Self> {
        let provider_label = provider.native_web_search_provider(&route)?;
        Some(Self {
            provider,
            route,
            provider_label,
            used: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Stable attribution for the active provider's native search service.
    #[must_use]
    pub const fn provider_label(&self) -> &'static str {
        self.provider_label
    }

    /// Runs at most one search, with the same query and result bounds as `web_search`.
    ///
    /// # Errors
    ///
    /// Returns the provider's bounded search error, including cancellation, unsupported capability,
    /// invalid input, rate limiting, or an unavailable provider service.
    pub async fn search(
        &self,
        query: &str,
        max_results: usize,
        cancellation: CancellationToken,
    ) -> Result<Vec<ProviderSearchResult>, ProviderError> {
        if query.trim().is_empty()
            || query.len() > 512
            || !(1..=20).contains(&max_results)
            || self.used.swap(true, Ordering::AcqRel)
        {
            return Err(ProviderError::InvalidRequest);
        }
        if cancellation.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        let mut results = self
            .provider
            .native_web_search(&self.route, query, max_results, cancellation)
            .await?;
        results.truncate(max_results);
        Ok(results)
    }
}

/// An implementation that may be called only after Runtime has committed dispatch admission.
pub trait RuntimeTool: Send + Sync {
    fn schema(&self) -> &ToolSchema;

    fn project_scope(&self) -> Option<ProjectId> {
        None
    }

    fn validate(&self, _context: &RunContext, _call: &ToolCall) -> bool {
        true
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_>;

    /// Invokes a host tool with its selected native-search capability, if any.
    fn invoke_with_native_search(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
        _native_search: Option<NativeSearchContext>,
    ) -> ToolFuture<'_> {
        self.invoke(context, call, cancellation)
    }
}

struct ListSeatsTool {
    project: ProjectId,
    schema: ToolSchema,
}

struct ListRetainedWorktreesTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for ListRetainedWorktreesTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }
    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }
    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            Ok(
                crate::team_composition::list_retained_worktrees(&context, &call, cancellation)
                    .await,
            )
        })
    }
}

impl RuntimeTool for ListSeatsTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let outcome = if call.arguments().get("project_id").is_some() {
                crate::team_composition::list_seats_of_project(
                    &context.runtime,
                    (context.run.run, context.run.owner),
                    &call,
                    cancellation,
                )
                .await
            } else {
                crate::team_composition::list_project_seats(
                    &context.runtime,
                    self.project,
                    &call,
                    cancellation,
                )
                .await
            };
            Ok(outcome)
        })
    }
}

struct ReadTaskResultTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for ReadTaskResultTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            Ok(crate::team_composition::read_project_task_result(
                &context.runtime,
                self.project,
                context.run.owner,
                context.run.run,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

struct ReadWorkOutcomeTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for ReadWorkOutcomeTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let runtime = context.runtime.clone();
            Ok(crate::team_composition::read_project_work_outcome(
                &runtime,
                self.project,
                context,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

struct SendMessageTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for SendMessageTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        _: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let runtime = context.runtime.clone();
            Ok(messaging::send_message(&runtime, context, &call).await)
        })
    }
}

struct CompleteWorkTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for CompleteWorkTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let runtime = context.runtime.clone();
            Ok(work_outcome::complete_work(&runtime, context, &call, cancellation).await)
        })
    }
}

struct CancelWorkTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for CancelWorkTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let runtime = context.runtime.clone();
            Ok(work_outcome::cancel_work(&runtime, context, &call, cancellation).await)
        })
    }
}

struct SetSeatPodTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for SetSeatPodTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, call: &ToolCall) -> bool {
        let target = call
            .arguments()
            .get("project_id")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        context.project() == Some(self.project) || target == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            Ok(crate::team_composition::set_seat_pod(
                &context.runtime,
                self.project,
                context.run.owner,
                context.run.run,
                context.run.owner,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

struct RenamePodTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for RenamePodTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, call: &ToolCall) -> bool {
        let target = call
            .arguments()
            .get("project_id")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        context.project() == Some(self.project) || target == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            Ok(crate::team_composition::rename_pod(
                &context.runtime,
                self.project,
                context.run.owner,
                context.run.run,
                context.run.owner,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

struct UpdateInstructionsTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for UpdateInstructionsTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let root = context.project_root.clone().ok_or(ToolFailure)?;
            Ok(crate::portable_instruction_update::update(
                &context.runtime,
                self.project,
                root,
                &context.run,
                context.tool_round,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

/// True when every path the call names is absolute, so no working folder is needed.
fn call_paths_are_absolute(call: &ToolCall) -> bool {
    let arguments = call.arguments();
    if call.name() == "project.apply_patch" {
        return arguments
            .get("patch")
            .and_then(serde_json::Value::as_str)
            .is_some_and(crate::project_apply_patch::patch_targets_are_absolute);
    }
    arguments
        .get("path")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|path| Path::new(path).is_absolute())
}

struct ShellTool {
    project: Option<ProjectId>,
    schema: ToolSchema,
}

impl RuntimeTool for ShellTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        self.project
    }

    fn validate(&self, context: &RunContext, call: &ToolCall) -> bool {
        let target = call
            .arguments()
            .get("project_id")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        (context.project() == self.project || (target.is_some() && target == self.project))
            && crate::project_shell::validate_project_shell_arguments(call.arguments()).is_ok()
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            // Hull chat has no project: its commands start in the user's home folder.
            let root = match self.project {
                Some(_) => context.project_root.clone(),
                None => std::env::home_dir(),
            };
            let action = call
                .arguments()
                .get("action")
                .and_then(serde_json::Value::as_str);
            let working_root = if matches!(action, None | Some("run" | "start")) {
                match (self.project, root) {
                    (Some(project), Some(root)) => {
                        match context.resolve_working_folder(project, root).await {
                            Ok(folder) => Some(folder),
                            Err(outcome) => return Ok(outcome),
                        }
                    }
                    (_, root) => root,
                }
            } else {
                None
            };
            let authority = match self.project {
                _ if call.arguments().get("project_id").is_some() => {
                    crate::bounded_process::ProcessAuthority::TargetedProject {
                        source: context.run.project(),
                        run: context.run.run,
                        owner: context.run.owner,
                    }
                }
                Some(project) => crate::bounded_process::ProcessAuthority::Project(project),
                None => crate::bounded_process::ProcessAuthority::Host,
            };
            Ok(context
                .runtime
                .execute_project_shell(
                    (working_root, self.project, authority),
                    &context.run,
                    &call,
                    cancellation,
                )
                .await)
        })
    }
}

struct BoundedProcessTool {
    project: ProjectId,
    root: PathBuf,
    executable: PathBuf,
    fixed_args: Arc<[String]>,
    limits: ProcessLimits,
    schema: ToolSchema,
}

impl RuntimeTool for BoundedProcessTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, call: &ToolCall) -> bool {
        context.project() == Some(self.project)
            && call.arguments()["input"]
                .as_str()
                .is_some_and(|value| value.len() <= self.limits.max_input_bytes)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let root = self.root.clone();
            if !context
                .runtime
                .blocking_call(move || Ok(hull_store::validate_project_root(&root).is_ok()))
                .await
                .map_err(|_| ToolFailure)?
            {
                return Ok(tool_error(
                    "invalid_project_root",
                    "The registered process root has changed or is unavailable; no tool was run.",
                ));
            }
            let Some(environment) = context.runtime.inner.shell_environment.as_ref() else {
                return Ok(tool_error(
                    "shell_environment_unavailable",
                    "Login shell environment is unavailable; command was not started.",
                ));
            };
            Ok(crate::bounded_process::run_bounded_process_with_output(
                crate::bounded_process::ProcessRunConfig {
                    authority: crate::bounded_process::ProcessAuthority::Project(self.project),
                    root: self.root.clone(),
                    executable: self.executable.clone(),
                    fixed_args: self.fixed_args.clone(),
                    stdin_data: call.arguments()["input"].as_str().map(str::to_owned),
                    timeout: Some(self.limits.timeout),
                    environment: environment.values.clone(),
                    max_input_bytes: self.limits.max_input_bytes,
                    max_output_bytes: self.limits.max_output_bytes,
                    capture_error_output: false,
                },
                &context.run,
                cancellation,
                None,
            )
            .await)
        })
    }
}

struct FileReadTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for FileReadTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, call: &ToolCall) -> bool {
        let target = call
            .arguments()
            .get("project_id")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        (context.project() == Some(self.project) || target == Some(self.project))
            && call
                .arguments()
                .get("path")
                .and_then(serde_json::Value::as_str)
                .is_some()
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let root = match context.file_working_folder(self.project, &call).await? {
                Ok(root) => root,
                Err(outcome) => return Ok(outcome),
            };
            Ok(context
                .runtime
                .project_file_read(
                    (self.project, call.arguments().get("project_id").is_some()),
                    root,
                    &context.run,
                    context.tool_round,
                    &call,
                    cancellation,
                )
                .await
                .unwrap_or_else(|error| {
                    let path = call.arguments()["path"].as_str().unwrap_or_default();
                    tool_error(
                        "file_read_failed",
                        format!(
                            "project file {path:?} could not be read: {}. Paths are relative to the project folder; list the directory to find the right one.",
                            file_read_reason(&error)
                        ),
                    )
                }))
        })
    }
}

pub(crate) fn file_read_reason(error: &crate::RuntimeError) -> &'static str {
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            return match io.kind() {
                std::io::ErrorKind::NotFound => "file not found",
                std::io::ErrorKind::PermissionDenied => "permission denied",
                std::io::ErrorKind::NotADirectory => "a parent of the path is not a directory",
                _ => "the file could not be opened",
            };
        }
        if cause.is::<std::string::FromUtf8Error>() {
            return "the file is not valid UTF-8 text";
        }
        source = cause.source();
    }
    if matches!(error, crate::RuntimeError::ArtifactWrite) {
        return "the path is not a regular file (it may be a directory)";
    }
    "the file could not be read"
}

struct FileEditTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for FileEditTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, call: &ToolCall) -> bool {
        let args = call.arguments();
        let target = args
            .get("project_id")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        (context.project() == Some(self.project) || target == Some(self.project))
            && args
                .get("path")
                .and_then(serde_json::Value::as_str)
                .is_some()
            && args["old_string"]
                .as_str()
                .is_some_and(|old| !old.is_empty())
            && args["new_string"].as_str().is_some()
            && args
                .get("replace_all")
                .is_none_or(serde_json::Value::is_boolean)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let root = match context.file_working_folder(self.project, &call).await? {
                Ok(root) => root,
                Err(outcome) => return Ok(outcome),
            };
            Ok(crate::project_edit::edit(
                &context.runtime,
                (self.project, call.arguments().get("project_id").is_some()),
                root,
                &context.run,
                context.tool_round,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

struct FileClaimTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for FileClaimTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, call: &ToolCall) -> bool {
        let args = call.arguments();
        let target = args
            .get("project_id")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        (context.project() == Some(self.project) || target == Some(self.project))
            && args.get("path").is_some_and(serde_json::Value::is_string)
            && args
                .get("release")
                .is_none_or(serde_json::Value::is_boolean)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let root = match context.file_working_folder(self.project, &call).await? {
                Ok(root) => root,
                Err(outcome) => return Ok(outcome),
            };
            let path = call.arguments()["path"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let release = call.arguments()["release"].as_bool().unwrap_or(false);
            let target = tokio::task::spawn_blocking(move || {
                crate::project_file_write::resolve_project_mutation_target(&root, &path, false)
            })
            .await
            .map_err(|_| ToolFailure)?;
            let Ok(target) = target else {
                return Ok(tool_error(
                    "invalid_path",
                    "file path could not be resolved",
                ));
            };
            let runtime = context.runtime.clone();
            let identity = target.identity.clone();
            let owner = context.run.owner;
            let run = context.run.run;
            let mutation_lock = runtime.inner.project_mutation_lock.clone();
            let claimed = tokio::task::spawn_blocking(move || {
                let _mutation = mutation_lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                runtime.set_file_claim_if_active(&identity, (owner, run), !release, &cancellation)
            })
            .await
            .map_err(|_| ToolFailure)?;
            let Ok(Some(())) = claimed else {
                if let Err(holder) = claimed {
                    let message = context.runtime.file_claim_message(holder).await;
                    return Ok(tool_error("file_claimed", message));
                }
                return Ok(ToolOutcome::Cancelled);
            };
            Ok(if release {
                tool_success(format!("released {}", target.display_path))
            } else {
                tool_success(format!("you are editing {}", target.display_path))
            })
        })
    }
}

struct PatchTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for PatchTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, call: &ToolCall) -> bool {
        let args = call.arguments();
        let target = args
            .get("project_id")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        (context.project() == Some(self.project) || target == Some(self.project))
            && args
                .get("patch")
                .and_then(serde_json::Value::as_str)
                .is_some()
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let root = match context.file_working_folder(self.project, &call).await? {
                Ok(root) => root,
                Err(outcome) => return Ok(outcome),
            };
            if !root.is_dir() {
                return Ok(invalid_tool_arguments());
            }
            Ok(context
                .runtime
                .apply_project_patch(
                    (self.project, call.arguments().get("project_id").is_some()),
                    root,
                    &context.run,
                    context.tool_round,
                    &call,
                    cancellation,
                )
                .await)
        })
    }
}

struct FileWriteTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for FileWriteTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, call: &ToolCall) -> bool {
        let args = call.arguments();
        let target = args
            .get("project_id")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        (context.project() == Some(self.project) || target == Some(self.project))
            && args
                .get("path")
                .and_then(serde_json::Value::as_str)
                .is_some()
            && args
                .get("content")
                .and_then(serde_json::Value::as_str)
                .is_some()
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let root = match context.file_working_folder(self.project, &call).await? {
                Ok(root) => root,
                Err(outcome) => return Ok(outcome),
            };
            Ok(context
                .runtime
                .project_file_write(self.project, root, &context.run, &call, cancellation)
                .await)
        })
    }
}

struct SearchTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for SearchTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, call: &ToolCall) -> bool {
        let args = call.arguments();
        let target = args
            .get("project_id")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        let valid_pattern = |field: &str| {
            args.get(field)
                .and_then(serde_json::Value::as_str)
                .is_some_and(|pattern| !pattern.is_empty() && pattern.len() <= 1024)
        };
        let safe_glob = |field: &str| {
            valid_pattern(field)
                && args
                    .get(field)
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|pattern| {
                        !Path::new(pattern).is_absolute()
                            && !pattern.split('/').any(|part| part == "..")
                    })
        };
        (context.project() == Some(self.project) || target == Some(self.project))
            && args.get("path").is_none_or(|path| path.as_str().is_some())
            && valid_pattern("pattern")
            && (self.schema.name != "project.grep"
                || args.get("glob").is_none_or(|_| safe_glob("glob")))
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let root = context
                .runtime
                .bound_project_root(self.project)
                .await
                .map_err(|_| ToolFailure)?;
            let root = root.path().to_path_buf();
            let root = if call_paths_are_absolute(&call) {
                root
            } else {
                match context.resolve_working_folder(self.project, root).await {
                    Ok(root) => root,
                    Err(outcome) => return Ok(outcome),
                }
            };
            let target = call
                .arguments()
                .get("project_id")
                .and_then(|value| serde_json::from_value(value.clone()).ok());
            let search = crate::project_search::ProjectSearchContext::from_dispatch(
                self.project,
                root,
                context.run.project(),
                target,
            );
            Ok(if self.schema.name == "project.grep" {
                crate::project_search::grep(search, &call, cancellation).await
            } else {
                crate::project_search::glob(search, &call, cancellation).await
            })
        })
    }
}

struct SetWorkingDirectoryTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for SetWorkingDirectoryTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            Ok(crate::seat_working_directory_tool::set_working_directory(
                &context.runtime,
                &context.run,
                context.attempt,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

struct ListActiveWorkTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for ListActiveWorkTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let outcome = if call.arguments().get("project_id").is_none() {
                crate::team_composition::list_project_active_work(
                    &context.runtime,
                    self.project,
                    (context.run.run, context.run.owner),
                    &call,
                    cancellation,
                )
                .await
            } else {
                crate::team_composition::list_active_work_of_project(
                    &context.runtime,
                    (context.run.run, context.attempt, context.run.owner),
                    &call,
                    cancellation,
                )
                .await
            };
            Ok(outcome)
        })
    }
}

struct RoutineListTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for RoutineListTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let runtime = context.runtime.clone();
            Ok(routine::list_own_routines(&runtime, context, &call, cancellation).await)
        })
    }
}

struct RoutineCreateTool {
    project: ProjectId,
    schema: ToolSchema,
}

struct RoutineStatusTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for RoutineStatusTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let runtime = context.runtime.clone();
            Ok(routine::read_routine_status(&runtime, context, &call, cancellation).await)
        })
    }
}

impl RuntimeTool for RoutineCreateTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let runtime = context.runtime.clone();
            Ok(routine::create_routine(&runtime, context, &call, cancellation).await)
        })
    }
}

struct RoutineCreateOwnTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for RoutineCreateOwnTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move { Ok(routine::create_own_routine(context, &call, cancellation).await) })
    }
}

struct RoutineCancelTool {
    project: ProjectId,
    schema: ToolSchema,
}

impl RuntimeTool for RoutineCancelTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        context.project() == Some(self.project)
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let runtime = context.runtime.clone();
            Ok(routine::cancel_own_routine(&runtime, context, &call, cancellation).await)
        })
    }
}

struct SkillTool {
    project: Option<ProjectId>,
    user_root: Option<PathBuf>,
    schema: ToolSchema,
}

impl RuntimeTool for SkillTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn project_scope(&self) -> Option<ProjectId> {
        self.project
    }

    fn validate(&self, context: &RunContext, _: &ToolCall) -> bool {
        self.project
            .is_none_or(|project| context.project() == Some(project))
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        let user_root = self.user_root.clone();
        Box::pin(async move {
            let name = call
                .arguments()
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let offset = call
                .arguments()
                .get("offset")
                .and_then(serde_json::Value::as_u64)
                .and_then(|offset| usize::try_from(offset).ok())
                .unwrap_or(0);
            Ok(crate::skill_tool::configured(
                &context.runtime,
                (context.run.project(), context.project_root, user_root),
                (name, offset),
                cancellation,
            )
            .await)
        })
    }
}

/// Host-configured tool implementation. The Runtime retains sole control of dispatch ordering.
#[derive(Clone)]
pub struct ToolRegistration {
    pub(crate) backend: ToolBackend,
    pub(crate) skill_user_root: Option<Option<PathBuf>>,
    schema: ToolSchema,
}

#[derive(Clone)]
pub(crate) enum ToolBackend {
    Host(Arc<dyn RuntimeTool>),
    BuiltinWeb(Arc<dyn RuntimeTool>),
    Mcp {
        project: Option<ProjectId>,
        session: Arc<McpSession>,
        catalog_revision: ContentHash,
    },
    /// A Hull lead tool that `tools::host` validates and runs itself.
    Lead,
    /// A project tool offered in Hull chat that needs a project seat run.
    ProjectRequired,
}

const MAX_PROCESS_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessLimits {
    pub timeout: Duration,
    /// Maximum stdin bytes accepted for this registered process.
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
    /// Maximum aggregate UTF-8 content bytes retained across the fixed arguments.
    pub max_fixed_args_bytes: usize,
    /// Maximum number of fixed arguments retained for this process, including empty arguments.
    pub max_fixed_args_count: usize,
}

impl ToolRegistration {
    pub(crate) fn project_scope(&self) -> Option<ProjectId> {
        match &self.backend {
            ToolBackend::Host(tool) | ToolBackend::BuiltinWeb(tool) => tool.project_scope(),
            ToolBackend::Mcp { project, .. } => *project,
            ToolBackend::Lead | ToolBackend::ProjectRequired => None,
        }
    }

    pub(crate) fn lead(schema: ToolSchema) -> Self {
        Self {
            backend: ToolBackend::Lead,
            skill_user_root: None,
            schema,
        }
    }

    pub(crate) fn project_required(schema: ToolSchema) -> Self {
        Self {
            backend: ToolBackend::ProjectRequired,
            skill_user_root: None,
            schema,
        }
    }

    #[must_use]
    pub fn new(tool: Arc<dyn RuntimeTool>) -> Self {
        let schema = tool.schema().clone();
        Self {
            backend: ToolBackend::Host(tool),
            skill_user_root: None,
            schema,
        }
    }

    pub(crate) fn builtin_web(tool: Arc<dyn RuntimeTool>) -> Self {
        let schema = tool.schema().clone();
        Self {
            backend: ToolBackend::BuiltinWeb(tool),
            skill_user_root: None,
            schema,
        }
    }

    /// Registers an MCP tool as `mcp__<server>__<tool>`, so it never collides with a built-in
    /// tool or another server's tool. Calls reach the server under the server's own name.
    pub(crate) fn mcp(
        project: Option<ProjectId>,
        session: Arc<McpSession>,
        catalog_revision: ContentHash,
        mut schema: ToolSchema,
    ) -> Self {
        schema.name = mcp_tool_name(session.key().server(), &schema.name);
        Self {
            backend: ToolBackend::Mcp {
                project,
                session,
                catalog_revision,
            },
            skill_user_root: None,
            schema,
        }
    }

    /// Registers a shell that runs commands from the active project's root.
    ///
    /// Calls may set a positive `timeout_seconds` deadline. If omitted, the command runs until
    /// completion or cancellation. Explicit deadlines have no Hull-defined 24-hour maximum and
    /// must fit the platform timer range.
    ///
    /// Runtime resolves the root from the current project when the tool is invoked. A `start`
    /// returns its task ID immediately and may report `queued` while active process capacity is
    /// occupied. A `run` waits and returns its first page. Use `read` with `after_offset` set to
    /// the previous page's `next_offset` while `has_more` is true; queued tasks start when capacity
    /// is available.
    /// Output remains readable by byte cursor only during the owning run and uses temporary disk
    /// space. Storage failures are reported as incomplete; commands are never retried automatically.
    /// The shell command is provided by the model and is not subject to the fixed-executable
    /// argument restrictions of [`Self::bounded_process`].
    #[must_use]
    pub fn project_shell(project: ProjectId) -> Self {
        Self::shell(Some(project))
    }

    /// Hull chat's shell, which runs in the user's home folder because no project is selected.
    pub(crate) fn host_shell() -> Self {
        Self::shell(None)
    }

    fn shell(project: Option<ProjectId>) -> Self {
        let schema = project_shell_schema();
        Self::new(Arc::new(ShellTool { project, schema }))
    }

    /// Registers an explicit, read-only skill loader for the current project and user roots.
    #[must_use]
    pub fn skill(user_root: impl Into<PathBuf>) -> Self {
        Self::skill_with_scope(None, Some(user_root.into()))
    }

    pub(crate) fn skill_with_scope(project: Option<ProjectId>, user_root: Option<PathBuf>) -> Self {
        let schema = schema(
            "skill",
            serde_json::json!({
                "type": "object",
                "description": "Load an installed skill's instructions by name, then follow them to do the task. Omit name to list the installed skills.",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Load this skill by its registered name. Omit to list available skills."
                    },
                    "offset": {
                        "type": "integer",
                        "description": "When listing, skip this many skills. The listing says which offset continues it."
                    }
                },
                "additionalProperties": false
            }),
        );
        let mut registration = Self::new(Arc::new(SkillTool {
            project,
            user_root: user_root.clone(),
            schema,
        }));
        registration.skill_user_root = Some(user_root);
        registration
    }

    /// Registers one explicitly host-authorized command with fixed arguments.
    ///
    /// The model supplies only bounded stdin data. It cannot select an executable, add
    /// arguments, alter environment variables, or choose a working directory. Runtime enforces
    /// the selected stdin limit and fixed arguments, and enforces the registration's timeout and
    /// output bound. On Unix, Runtime kills the owned process group and bounds the final output
    /// drain. A descendant that calls `setsid` and escapes that group may outlive the timeout.
    /// Runtime reports a timeout as an error rather than as success.
    ///
    /// # Errors
    ///
    /// Returns an error when the executable, project root, tool name, arguments, or resource
    /// limits do not satisfy the bounded-process registration policy.
    pub fn bounded_process(
        project: ProjectId,
        root: impl Into<PathBuf>,
        tool_name: &str,
        executable: impl Into<PathBuf>,
        fixed_args: Vec<String>,
        limits: ProcessLimits,
    ) -> Result<Self, ToolRegistrationError> {
        let fixed_args_bytes = fixed_args
            .iter()
            .try_fold(0usize, |total, arg| total.checked_add(arg.len()));
        let root = std::fs::canonicalize(root.into()).map_err(|_| ToolRegistrationError)?;
        if !root.is_dir()
            || !valid_tool_name(tool_name)
            || limits.timeout.is_zero()
            || tokio::time::Instant::now()
                .checked_add(limits.timeout)
                .is_none()
            || limits.max_input_bytes == 0
            || limits.max_output_bytes == 0
            || limits.max_output_bytes > MAX_PROCESS_OUTPUT_BYTES
            || fixed_args.len() > limits.max_fixed_args_count
            || fixed_args_bytes.is_none_or(|bytes| bytes > limits.max_fixed_args_bytes)
            || fixed_args.iter().any(|arg| arg.contains('\0'))
        {
            return Err(ToolRegistrationError);
        }
        let executable =
            std::fs::canonicalize(executable.into()).map_err(|_| ToolRegistrationError)?;
        if !executable.is_file() {
            return Err(ToolRegistrationError);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if std::fs::metadata(&executable)
                .map_err(|_| ToolRegistrationError)?
                .permissions()
                .mode()
                & 0o111
                == 0
            {
                return Err(ToolRegistrationError);
            }
        }
        let schema = schema(
            tool_name,
            serde_json::json!({
                "type": "object",
                "properties": {"input": {"type": "string"}},
                "required": ["input"],
                "additionalProperties": false
            }),
        );
        Ok(Self::new(Arc::new(BoundedProcessTool {
            project,
            root,
            executable,
            fixed_args: fixed_args
                .into_iter()
                .map(|arg| String::from(arg.into_boxed_str()))
                .collect::<Vec<_>>()
                .into(),
            limits,
            schema,
        })))
    }

    #[must_use]
    pub fn schema(&self) -> &ToolSchema {
        &self.schema
    }
}

fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn schema(name: &str, schema: serde_json::Value) -> ToolSchema {
    let schema_json = schema.to_string();
    let schema_hash = hull_core::ContentHash::sha256(schema_json.as_bytes());
    ToolSchema {
        name: name.to_owned(),
        version: 1,
        schema,
        schema_hash,
    }
}

pub(crate) fn project_shell_schema() -> hull_core::ToolSchema {
    schema(
        "shell",
        serde_json::json!({
            "type": "object",
            "description": "Run /bin/sh with the login environment. Only your own project's shell gets its secrets. Use compgen -e for names and reference $NAME directly. Never print values or ask for them in chat.",
            "properties": {
                "project_id": {"type": "string", "description": "Target project ID; omit to use the current project. Hull chat runs in the user's home folder when omitted."},
                "action": {
                    "type": "string",
                    "enum": ["run", "start", "read", "cancel"],
                    "description": "run waits for the command and returns its output; use it for quick commands. For anything that may take over a minute, such as builds, test suites, installs, deploys or waiting on CI, use start with wake_on_exit, then do other work or end the turn. start returns a task_id immediately and may report queued. If a message arrives for you while run waits, the command keeps running in the background and you get one message when it exits. If has_more is true, use read with the task_id and after_offset set to next_offset. Do not poll a running task; read it only for live output the user needs or after a wake. Cancel only when the work should stop. Output is temporary and ends with the run unless the command wakes you; storage errors mean output is incomplete and the command is not retried. When a command's shell exits, children it left running are stopped and its result returns within 5 seconds."
                },
                "command": {"type": "string"},
                "wake_on_exit": {
                    "type": "boolean",
                    "description": "With start only: keep the command running after this run ends and, when it exits, send you its task_id and exit status once, starting a turn if you are idle. Output stays readable with read for an hour. cancel also cancels the wake. Start `sleep N` with it as a timer."
                },
                "timeout_seconds": {
                    "type": "integer",
                    "description": "Optional positive whole-command deadline in seconds. Omit to run until completion or cancellation. No Hull-defined upper cap; platform timer range applies."
                },
                "task_id": {
                    "type": "string",
                    "description": "Use the task_id returned by run or start with read or cancel, including while its status is queued."
                },
                "after_offset": {"type": "integer", "description": "Byte cursor from the previous read; omit for the beginning."},
                "max_bytes": {"type": "integer", "description": "Maximum output bytes per page, up to 65536 (a UTF-8 character may exceed a tiny page)."}
            },
            "required": [],
            "additionalProperties": false
        }),
    )
}
