mod mcp;
mod validation;

use super::{
    NativeSearchContext, PreToolUseSpec, Runtime, RuntimeError, ToolExecutionContext, ToolFailure,
    tool_outcome_class,
};
use crate::ToolRegistration;
use crate::tools::{RuntimeTool, ToolBackend, invalid_tool_arguments};
use hull_core::{
    ContentBlock, Message, MessageId, ProjectFolders, ProjectId, Role, ToolCall, ToolOutcome,
};
use hull_mcp::{McpError, McpSession};
use hull_providers::ProviderError;
use std::{collections::BTreeMap, path::Path, time::Duration};
use tokio_util::sync::CancellationToken;
use validation::validate_tool_backend;

/// Where a call's result is saved.
#[derive(Clone, Copy)]
pub(crate) enum Record {
    /// A direct call's result joins the transcript.
    Transcript,
    /// A script gets the result itself; the transcript holds what `code_mode` returns.
    Script,
}

/// A call that was dispatched and followed by its hooks.
pub(crate) struct ToolRun {
    /// The call that ran, which a hook may have changed.
    pub(crate) call: ToolCall,
    /// The tool message holding the result.
    pub(crate) message: Message,
    /// What `PostToolUse` added to the chat.
    pub(crate) feedback: Vec<Message>,
    pub(crate) hooks_succeeded: bool,
}

impl Runtime {
    /// The one path for a call, direct or from a script: dispatch, save the result, then run
    /// `PostToolUse` if it worked, as in Claude Code.
    pub(crate) async fn run_tool_call(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
        native_search: Option<NativeSearchContext>,
        record: Record,
    ) -> Result<ToolRun, RuntimeError> {
        let run = context.run.clone();
        let attempt = context.attempt;
        // Boxed, because the wrapper would otherwise copy a large dispatch future onto the stack.
        let (call, result) =
            Box::pin(self.dispatch_tool(context, call, cancellation.clone(), native_search))
                .await?;
        let message = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(result)],
        );
        if matches!(record, Record::Transcript) {
            self.persist_transcript(run.run, attempt, message.clone())
                .await?;
        }
        let (feedback, hooks_succeeded) = match message.content() {
            [ContentBlock::ToolResult(result)]
                if matches!(result.outcome(), ToolOutcome::Success { .. }) =>
            {
                self.run_post_tool_use_hooks(&run, attempt, &call, result.outcome(), cancellation)
                    .await?
            }
            _ => (Vec::new(), true),
        };
        Ok(ToolRun {
            call,
            message,
            feedback,
            hooks_succeeded,
        })
    }

    /// Runs the PreToolUse hooks for `call`: the call to dispatch, possibly replaced by a hook,
    /// or the call with the outcome that ends it.
    pub(crate) async fn prepare_tool_call(
        &self,
        context: &hull_core::RunContext,
        attempt: hull_core::AttemptId,
        call: ToolCall,
        schema: &hull_core::ToolSchema,
        cancellation: &CancellationToken,
    ) -> Result<Result<ToolCall, (ToolCall, ToolOutcome)>, RuntimeError> {
        let call = match self.hook_paths_for_run(context.project()) {
            Some(paths) => match self
                .run_pre_tool_use_hooks(PreToolUseSpec {
                    paths: &paths,
                    context,
                    attempt,
                    schema: &schema.schema,
                    call: call.clone(),
                    cancellation: cancellation.clone(),
                })
                .await
            {
                Ok(Ok(transformed)) => transformed,
                Ok(Err(outcome)) => return Ok(Err((call, outcome))),
                Err(RuntimeError::Provider(ProviderError::Cancelled)) => {
                    return Ok(Err((call, ToolOutcome::Cancelled)));
                }
                Err(RuntimeError::InvalidToolArguments) => {
                    return Ok(Err((call, invalid_tool_arguments())));
                }
                Err(error) => return Err(error),
            },
            None => call,
        };
        if cancellation.is_cancelled() {
            return Ok(Err((call, ToolOutcome::Cancelled)));
        }
        Ok(Ok(call))
    }
}

/// How long a tool may run without returning a result. Longer than Hull's five-minute MCP
/// deadline, so that error, which names its cause, reaches the model first.
pub(crate) const TOOL_RESULT_LIMIT: Duration = Duration::from_secs(330);

/// The error code of a call whose outcome is unknown because it ran out of time.
pub(crate) const TOOL_TIMED_OUT: &str = "tool_timed_out";

/// Runs a tool and stops waiting for it at [`TOOL_RESULT_LIMIT`], so one that never returns
/// cannot hold its seat. Dropping the call discards a late result. `shell` has its own limits and
/// moves aside for messages; `code_mode` waits only on calls that each pass through here.
pub(crate) async fn run_tool<F>(
    name: &str,
    cancellation: CancellationToken,
    run: impl FnOnce(CancellationToken) -> F,
) -> Result<ToolOutcome, RuntimeError>
where
    F: Future<Output = Result<ToolOutcome, RuntimeError>>,
{
    if matches!(name, "shell" | "code_mode") {
        return run(cancellation).await;
    }
    let stop = cancellation.child_token();
    // Boxed, because the wrapper would otherwise copy a large tool future onto the stack again.
    let call = Box::pin(run(stop.clone()));
    if let Ok(result) = tokio::time::timeout(TOOL_RESULT_LIMIT, call).await {
        return result;
    }
    stop.cancel();
    Ok(crate::tools::tool_error(
        TOOL_TIMED_OUT,
        format!(
            "{name} returned no result in {} seconds, so Hull stopped waiting. It may still have acted; check its effects before retrying. It is not replayed.",
            TOOL_RESULT_LIMIT.as_secs()
        ),
    ))
}

/// File tools whose paths may start with a project folder's name.
const FOLDER_PATH_TOOLS: [&str; 7] = [
    "project.read_file",
    "project.write_file",
    "project.edit",
    "project.apply_patch",
    "project.grep",
    "project.glob",
    "project.list_dir",
];

/// Makes a relative path that names a project folder absolute, so `api/README.md` reaches the
/// `api` folder from any working folder. The transcript keeps the call as the model wrote it.
fn resolve_folder_paths(call: &ToolCall, folders: &ProjectFolders) -> ToolCall {
    if !folders.is_multiple() {
        return call.clone();
    }
    let resolve = |path: &str| match folders.named(Path::new(path)) {
        Some(_) => folders
            .resolve(folders.root(), Path::new(path))
            .display()
            .to_string(),
        None => path.to_owned(),
    };
    let mut arguments = call.arguments().clone();
    if let Some(path) = arguments.get_mut("path")
        && let Some(text) = path.as_str()
    {
        *path = resolve(text).into();
    }
    if call.name() == "project.apply_patch"
        && let Some(patch) = arguments.get_mut("patch")
        && let Some(text) = patch.as_str()
    {
        *patch = crate::project_apply_patch::map_patch_targets(text, resolve).into();
    }
    let Ok(mut resolved) = ToolCall::new(call.id(), call.name(), arguments) else {
        return call.clone();
    };
    if let Some(id) = call.provider_call_id() {
        resolved = resolved.with_provider_call_id(id.clone());
    }
    resolved
}

pub(super) async fn invoke_runtime_tool(
    tool: &dyn RuntimeTool,
    context: ToolExecutionContext,
    call: ToolCall,
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> ToolOutcome {
    match tool
        .invoke_with_native_search(context, call, cancellation, native_search)
        .await
    {
        Ok(outcome) => outcome,
        Err(ToolFailure) => ToolOutcome::Error {
            code: "tool_failed".into(),
            message: "tool execution failed; check state before retrying".into(),
        },
    }
}

fn finish_tool_call(
    call: ToolCall,
    outcome: ToolOutcome,
) -> Result<(ToolCall, hull_core::ToolResult), RuntimeError> {
    let result = hull_core::ToolResult::new(call.id(), outcome);
    Ok((call, result))
}

async fn dispatch_host_tool(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: ToolCall,
    schema: &hull_core::ToolSchema,
    cancellation: CancellationToken,
    native_search: Option<NativeSearchContext>,
) -> Result<(ToolCall, hull_core::ToolResult), RuntimeError> {
    let (call, outcome) =
        crate::tools::host::dispatch(runtime, context, call, schema, cancellation, native_search)
            .await?;
    finish_tool_call(call, outcome)
}

/// Built-in registrations, built once: `.0` runs in every scope and `.1` only in Hull chat.
fn builtin_tools() -> &'static (
    BTreeMap<String, ToolRegistration>,
    BTreeMap<String, ToolRegistration>,
) {
    static BUILTIN: std::sync::OnceLock<(
        BTreeMap<String, ToolRegistration>,
        BTreeMap<String, ToolRegistration>,
    )> = std::sync::OnceLock::new();
    BUILTIN.get_or_init(|| {
        let by_name = |registrations: Vec<ToolRegistration>| {
            registrations
                .into_iter()
                .map(|registration| (registration.schema().name.clone(), registration))
                .collect()
        };
        // Only Hull chat changes which projects the user has, what was learned about them, or the
        // models of existing seats.
        let (chat_host, host): (Vec<_>, Vec<_>) = crate::tools::host::tool_schemas()
            .into_iter()
            .partition(|schema| {
                matches!(
                    schema.name.as_str(),
                    "add_project"
                        | "correct_profile"
                        | "set_seat_models"
                        | "list_routines"
                        | "change_routine"
                )
            });
        let everywhere = host
            .into_iter()
            .chain([crate::tools::skill_install::schema()])
            .map(ToolRegistration::lead)
            .collect();
        // Hull chat shares the seats' catalog: it aims a targetable project tool at a project
        // by ID, and a seat uses its own project's registrations.
        let chat_only = crate::tools::targetable_tool_schemas()
            .into_iter()
            .map(ToolRegistration::project_required)
            .chain([ToolRegistration::host_shell()])
            .chain(chat_host.into_iter().map(ToolRegistration::lead))
            .collect();
        (by_name(everywhere), by_name(chat_only))
    })
}

impl Runtime {
    /// The one tool a run in this scope can execute under `name`, or none. Precedence matches
    /// `scope_tools`, so discovery and execution agree, without copying the catalog.
    pub(crate) fn scope_tool(
        &self,
        project: Option<ProjectId>,
        name: &str,
    ) -> Result<Option<ToolRegistration>, RuntimeError> {
        let key = |scope| (scope, name.to_owned());
        let (everywhere, chat_only) = builtin_tools();
        let mut registration = if project.is_none() {
            chat_only.get(name).or_else(|| everywhere.get(name))
        } else {
            everywhere.get(name).filter(|_| name != "send_message")
        }
        .cloned();
        if let Some(host_mcp) = self
            .inner
            .host_mcp
            .read()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .tools
            .get(name)
        {
            registration = Some(host_mcp.clone());
        }
        if let Some(host) = self.inner.tools.get(&key(None)) {
            registration = Some(host.clone());
        }
        if let Some(project) = project {
            if let Some(project_tool) = self.inner.tools.get(&key(Some(project))) {
                registration = Some(project_tool.clone());
            }
            if let Some(project_host) = self
                .inner
                .project_host_contexts
                .read()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .get(&project)
                .and_then(|context| context.tools.get(name))
            {
                registration = Some(project_host.clone());
            }
        }
        Ok(registration)
    }

    /// Every tool a run in this scope can execute, by name. A run's tool list reads this and
    /// dispatch reads `scope_tool`, so the model is offered exactly what can run.
    pub(crate) fn scope_tools(
        &self,
        project: Option<ProjectId>,
    ) -> Result<BTreeMap<String, ToolRegistration>, RuntimeError> {
        let (everywhere, chat_only) = builtin_tools();
        let mut names: std::collections::BTreeSet<String> = everywhere.keys().cloned().collect();
        if project.is_none() {
            names.extend(chat_only.keys().cloned());
        }
        names.extend(
            self.inner
                .host_mcp
                .read()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .tools
                .keys()
                .cloned(),
        );
        for scope in std::iter::once(None).chain(project.map(Some)) {
            names.extend(
                self.inner
                    .tools
                    .keys()
                    .filter(|(tool_project, _)| *tool_project == scope)
                    .map(|(_, name)| name.clone()),
            );
        }
        if let Some(project) = project
            && let Some(context) = self
                .inner
                .project_host_contexts
                .read()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .get(&project)
        {
            names.extend(context.tools.keys().cloned());
        }
        names
            .into_iter()
            .try_fold(BTreeMap::new(), |mut tools, name| {
                if let Some(registration) = self.scope_tool(project, &name)? {
                    tools.insert(name, registration);
                }
                Ok(tools)
            })
    }

    pub(crate) async fn prepare_seat_project(
        &self,
        project: ProjectId,
    ) -> Result<(), RuntimeError> {
        // A caller-supplied project tool set must not be expanded or replaced on delivery.
        if self
            .inner
            .tools
            .keys()
            .any(|(scope, _)| *scope == Some(project))
        {
            return Ok(());
        }
        self.open_project_context(project).await
    }

    async fn open_project_context(&self, project: ProjectId) -> Result<(), RuntimeError> {
        if self.has_project_context(project) {
            return Ok(());
        }
        // Without a host data folder, the Runtime's project tools were registered at startup.
        let Some(data_dir) = self.inner.data_dir.clone() else {
            return Ok(());
        };
        self.register_host_project_context(&data_dir, project)
            .await
            .map_err(|error| {
                tracing::warn!(%project, %error, "project context could not open");
                RuntimeError::InvalidProjectRoot
            })
    }

    fn unavailable_tool(
        &self,
        scope: Option<ProjectId>,
        call: ToolCall,
    ) -> Result<(ToolCall, hull_core::ToolResult), RuntimeError> {
        if scope.is_some() && call.name() == "add_project" {
            return finish_tool_call(
                call,
                ToolOutcome::Denied {
                    reason: "Only Hull chat adds projects. Use the folder's path instead.".into(),
                },
            );
        }
        if scope.is_none()
            && matches!(
                builtin_tools().1.get(call.name()).map(|tool| &tool.backend),
                Some(ToolBackend::ProjectRequired)
            )
        {
            let name = call.name().to_owned();
            return finish_tool_call(
                call,
                crate::tools::tool_error(
                    "unknown_tool",
                    format!(
                        "`{name}` belongs to a project seat. Delegate it to the project's lead or a seat with send_message."
                    ),
                ),
            );
        }
        let registered_elsewhere = self
            .inner
            .project_host_contexts
            .read()
            .is_ok_and(|contexts| {
                contexts.iter().any(|(project, context)| {
                    Some(*project) != scope && context.tools.contains_key(call.name())
                })
            })
            || self
                .inner
                .tools
                .keys()
                .any(|(project, name)| *project != scope && name == call.name());
        if registered_elsewhere {
            return finish_tool_call(
                call,
                ToolOutcome::Denied {
                    reason: "tool is not authorized for this project".into(),
                },
            );
        }
        if scope.is_none() {
            // Hull chat keeps running when a tool disappears between offer and call.
            let name = call.name().to_owned();
            return finish_tool_call(
                call,
                crate::tools::tool_error("unknown_tool", format!("`{name}` is unavailable.")),
            );
        }
        Err(RuntimeError::UnknownTool)
    }

    /// The project root a project tool runs in. File tools given an absolute path run without a
    /// bound root, from the project's stored root.
    async fn tool_project_root(
        &self,
        project: ProjectId,
        backend: &ToolBackend,
        call: &ToolCall,
    ) -> Result<Result<std::path::PathBuf, ToolOutcome>, RuntimeError> {
        let root_independent_file_tool = match call.name() {
            "project.read_file" | "project.write_file" | "project.edit" => call
                .arguments()
                .get("path")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|path| Path::new(path).is_absolute()),
            "project.apply_patch" => call
                .arguments()
                .get("patch")
                .and_then(serde_json::Value::as_str)
                .is_some_and(crate::project_apply_patch::patch_targets_are_absolute),
            _ => false,
        };
        if root_independent_file_tool {
            return match backend {
                ToolBackend::Host(_) => Ok(Ok(self.project_root_path(project).await?)),
                _ => Err(RuntimeError::ProjectRootChanged),
            };
        }
        match self.bound_project_root(project).await {
            Ok(root) => Ok(Ok(root.path().to_path_buf())),
            Err(RuntimeError::ProjectRootChanged) => Ok(Err(ToolOutcome::Error {
                code: "invalid_project_root".into(),
                message:
                    "The registered project root has changed or is unavailable; no tool was run."
                        .into(),
            })),
            Err(error) => Err(error),
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "One linear validate-then-dispatch path."
    )]
    #[tracing::instrument(
        name = "runtime.tool",
        skip_all,
        fields(
            run_id = %execution_context.run.run,
            attempt_id = %execution_context.attempt,
            tool_call_id = %call.id(),
            tool_round = execution_context.tool_round,
        )
    )]
    pub(super) async fn dispatch_tool(
        &self,
        execution_context: ToolExecutionContext,
        mut call: ToolCall,
        cancellation: CancellationToken,
        native_search: Option<NativeSearchContext>,
    ) -> Result<(ToolCall, hull_core::ToolResult), RuntimeError> {
        let context = &execution_context.run;
        let attempt = execution_context.attempt;
        // Hull tools read a null project the same as an omitted one. `answer_decision` requires
        // it: there, null names a Hull chat question. An empty project names the current project
        // only from a project run, never a Hull chat command in the user's home folder.
        if !call.name().starts_with("mcp__") && call.name() != "answer_decision" {
            call.omit_blank_argument("project_id", context.project().is_some());
        }
        let targetable_tool = crate::tools::targetable_tool_schemas()
            .iter()
            .any(|schema| schema.name == call.name());
        let target_argument = targetable_tool
            .then(|| call.arguments().get("project_id").cloned())
            .flatten();
        let targeted_project = match target_argument.as_ref() {
            Some(value) => match serde_json::from_value::<ProjectId>(value.clone()) {
                Ok(project) => Some(project),
                Err(_) => {
                    return finish_tool_call(
                        call,
                        crate::tools::tool_error(
                            "invalid_tool_arguments",
                            "project_id must identify a project, so nothing ran. Pass an id from list_projects; a seat working in its own project leaves it out.",
                        ),
                    );
                }
            },
            None => None,
        };
        if let Some(project) = targeted_project {
            let caller = (context.run, attempt, context.owner);
            if self
                .store_call(move |store| {
                    store.validate_project_target_for_run_owner(project, caller)
                })
                .await
                .is_err()
            {
                return finish_tool_call(
                    call,
                    crate::tools::tool_error(
                        "not_authorized",
                        "The run or target project is unavailable.",
                    ),
                );
            }
            if self.open_project_context(project).await.is_err() {
                return finish_tool_call(
                    call,
                    crate::tools::tool_error(
                        "invalid_project_root",
                        "The target project could not be opened; no tool was run.",
                    ),
                );
            }
        }
        // A targeted call runs the target project's own registration.
        let scope = if targetable_tool {
            targeted_project.or_else(|| context.project())
        } else {
            context.project()
        };
        // Most calls are local. Only a host MCP registration needs the reaper gate, so a slow
        // reconnect cannot delay unrelated tools in another seat.
        let mut registration = {
            let registration = self.scope_tool(scope, call.name())?;
            if !matches!(
                registration.as_ref().map(|tool| &tool.backend),
                Some(ToolBackend::Mcp { project: None, .. })
            ) {
                registration
            } else {
                let _permit = self
                    .inner
                    .host_mcp_mutation_gate
                    .acquire()
                    .await
                    .map_err(|_| RuntimeError::ShuttingDown)?;
                let registration = self.scope_tool(scope, call.name())?;
                if matches!(
                    registration.as_ref().map(|tool| &tool.backend),
                    Some(ToolBackend::Mcp { project: None, .. })
                ) {
                    self.touch_host_mcp();
                }
                registration
            }
        };
        // An idle host server was stopped, or its session ended; a run that prepared its tools
        // earlier connects it again.
        let lost = registration.as_ref().is_none_or(|tool| {
            matches!(&tool.backend, ToolBackend::Mcp { project: None, session, .. } if session.is_lost())
        });
        if lost && self.start_host_mcp_for(call.name()).await.is_ok() {
            registration = self.scope_tool(scope, call.name())?;
        }
        let Some(mut registration) = registration else {
            return self.unavailable_tool(scope, call);
        };
        if matches!(registration.backend, ToolBackend::ProjectRequired) {
            return finish_tool_call(
                call,
                crate::tools::tool_error(
                    "project_required",
                    "This tool needs a project. Select one with project_id, or run it from an active project seat run.",
                ),
            );
        }
        if matches!(registration.backend, ToolBackend::Lead) {
            return dispatch_host_tool(
                self,
                execution_context,
                call,
                registration.schema(),
                cancellation,
                native_search,
            )
            .await;
        }
        let project_root = match (scope, &registration.backend) {
            (None, _) | (_, ToolBackend::Mcp { project: None, .. }) => None,
            (Some(project), backend) => {
                match self.tool_project_root(project, backend, &call).await? {
                    Ok(root) => Some(root),
                    Err(outcome) => return finish_tool_call(call, outcome),
                }
            }
        };
        let is_mcp = matches!(&registration.backend, ToolBackend::Mcp { .. });
        if call.provider_call_id().is_none() {
            return finish_tool_call(call, invalid_tool_arguments());
        }
        if !is_mcp
            && let Some(outcome) =
                crate::tools::invalid_tool_arguments_for(registration.schema(), call.arguments())
        {
            return finish_tool_call(call, outcome);
        }
        call = match self
            .prepare_tool_call(context, attempt, call, registration.schema(), &cancellation)
            .await?
        {
            Ok(call) => call,
            Err((call, outcome)) => return finish_tool_call(call, outcome),
        };
        if matches!(
            &registration.backend,
            ToolBackend::Mcp { project: None, .. }
        ) {
            let (approved_session, approved_catalog, approved_schema) = match &registration.backend
            {
                ToolBackend::Mcp {
                    project: None,
                    session,
                    catalog_revision,
                } => (
                    session.key().clone(),
                    catalog_revision.clone(),
                    registration.schema().schema_hash.clone(),
                ),
                _ => return self.unavailable_tool(scope, call),
            };
            let latest = {
                let _permit = self
                    .inner
                    .host_mcp_mutation_gate
                    .acquire()
                    .await
                    .map_err(|_| RuntimeError::ShuttingDown)?;
                let latest = self.scope_tool(scope, call.name())?;
                if matches!(
                    latest.as_ref().map(|tool| &tool.backend),
                    Some(ToolBackend::Mcp { project: None, .. })
                ) {
                    self.touch_host_mcp();
                }
                latest
            };
            registration = if let Some(latest) = latest {
                latest
            } else {
                self.start_host_mcp_for(call.name()).await?;
                self.scope_tool(scope, call.name())?
                    .ok_or(RuntimeError::UnknownTool)?
            };
            if !matches!(
                &registration.backend,
                ToolBackend::Mcp { project: None, session, catalog_revision }
                    if session.key() == &approved_session
                        && catalog_revision == &approved_catalog
                        && registration.schema().schema_hash == approved_schema
            ) {
                return finish_tool_call(
                    call,
                    crate::tools::tool_error(
                        "tool_changed",
                        "The tool changed while its approval was being checked; no tool was run.",
                    ),
                );
            }
        }
        if let ToolBackend::Mcp {
            project: Some(project),
            ..
        } = &registration.backend
            && Some(*project) != context.project()
        {
            return finish_tool_call(
                call,
                ToolOutcome::Denied {
                    reason: "MCP server is not authorized for this project".into(),
                },
            );
        }
        if (targetable_tool && call.arguments().get("project_id") != target_argument.as_ref())
            || (targeted_project.is_some()
                && !(targetable_tool
                    && matches!(&registration.backend, ToolBackend::Host(tool) if tool.project_scope() == targeted_project)))
        {
            return finish_tool_call(
                call,
                crate::tools::tool_error(
                    "not_authorized",
                    "The selected project changed during dispatch.",
                ),
            );
        }
        if validate_tool_backend(&registration.backend, context, &call).is_err() {
            return finish_tool_call(call, invalid_tool_arguments());
        }
        if cancellation.is_cancelled() {
            return finish_tool_call(call, ToolOutcome::Cancelled);
        }

        let activity_guard = if is_mcp {
            None
        } else {
            self.inner.tool_activity.begin(
                context.run,
                attempt,
                call.id(),
                crate::tool_activity::description(call.name()).map(str::to_owned),
            )
        };
        let outcome = run_tool(call.name(), cancellation, |cancellation| async {
            Ok(match &registration.backend {
                ToolBackend::Mcp { .. } => {
                    mcp::invoke_registered_mcp(
                        self,
                        &execution_context,
                        &call,
                        &registration,
                        cancellation,
                    )
                    .await?
                }
                ToolBackend::Host(_) | ToolBackend::BuiltinWeb(_)
                    if cancellation.is_cancelled() =>
                {
                    ToolOutcome::Cancelled
                }
                ToolBackend::Host(tool) | ToolBackend::BuiltinWeb(tool) => {
                    let mut tool_execution_context = execution_context.clone();
                    tool_execution_context.project_root = project_root;
                    let resolved = match scope {
                        Some(project) if FOLDER_PATH_TOOLS.contains(&call.name()) => {
                            let folders = if context.project() == Some(project) {
                                self.seat_folders(project, context.owner).await?.0
                            } else {
                                self.project_folders(project).await?
                            };
                            resolve_folder_paths(&call, &folders)
                        }
                        _ => call.clone(),
                    };
                    invoke_runtime_tool(
                        tool.as_ref(),
                        tool_execution_context,
                        resolved,
                        cancellation,
                        native_search,
                    )
                    .await
                }
                // Returned above: lead tools run through `tools::host`.
                ToolBackend::Lead | ToolBackend::ProjectRequired => {
                    return Err(RuntimeError::UnknownTool);
                }
            })
        })
        .await?;
        drop(activity_guard);
        tracing::info!(
            outcome = tool_outcome_class(&outcome),
            "tool execution finished"
        );
        finish_tool_call(call, outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_registration_shadows_host_in_listing_and_lookup() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let runtime = crate::tests::test_runtime_with_tools(
            root.path(),
            std::sync::Arc::new(crate::testing::ScriptedProvider::new(vec![])),
            vec![
                ToolRegistration::host_shell(),
                ToolRegistration::project_shell(project),
            ],
        );

        let listed = runtime.scope_tools(Some(project)).unwrap();
        let looked_up = runtime.scope_tool(Some(project), "shell").unwrap().unwrap();
        assert_eq!(listed["shell"].project_scope(), Some(project));
        assert_eq!(looked_up.project_scope(), Some(project));
    }
}
