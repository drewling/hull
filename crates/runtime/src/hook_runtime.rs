use super::bounded_process::{ProcessOutput, ProcessRunConfig, run_bounded_process};
use super::{
    AttemptId, CancellationToken, ContentBlock, Message, MessageId, PathBuf, PreToolUseSpec,
    ProjectId, ProviderError, Role, RunContext, Runtime, RuntimeError, ToolCall, ToolOutcome,
    hook_diagnostic_message, hooks, tool_outcome_class, tool_schema,
};
use hull_core::ProjectFolders;
use std::path::Path;

mod events;
mod precompact;
mod tool_names;
pub(super) use precompact::AutomaticCompactionHooks;

/// What a seat's chat got from `SessionStart`, repeated on its later turns. Claude Code runs the
/// event once per session and keeps the context; Hull drops a turn's system messages.
#[derive(Clone)]
pub(crate) struct SessionContext {
    /// The chat's newest summary when the hooks ran, so compaction runs them again.
    summary: Option<MessageId>,
    texts: Vec<String>,
}

struct HookExecutionSpec<'a> {
    paths: &'a hooks::HookConfigPaths,
    handler: &'a hooks::HookHandler,
    context: &'a RunContext,
    attempt: AttemptId,
    event_input: serde_json::Value,
}

struct PreparedHookInvocation {
    note: Message,
    stdin: String,
}

fn hook_failure_detail(
    handler: &hooks::HookHandler,
    result: &hooks::HookResult,
    parse_error: &str,
) -> String {
    let outcome = &result.outcome;
    let status = match (&result.output, outcome) {
        (_, ToolOutcome::Error { code, .. }) if code == "process_output_limit" => code.clone(),
        (Some(output), _) => output.exit_code.map_or_else(
            || "terminated by signal".to_owned(),
            |code| format!("exit {code}"),
        ),
        (_, ToolOutcome::Error { code, .. }) => code.clone(),
        (_, ToolOutcome::Success { .. }) => "exit 0".to_owned(),
        (_, ToolOutcome::Denied { .. }) => "denied".to_owned(),
        (_, ToolOutcome::Cancelled) => "cancelled".to_owned(),
    };
    if matches!(outcome, ToolOutcome::Error { code, .. } if code == "process_timeout") {
        return format!(
            "{} hook timed out after {}s",
            handler.event.as_str(),
            handler.timeout.as_secs(),
        );
    }
    // Commands and stderr can contain credentials in arbitrary formats, so neither is persisted.
    // Only the name of a program that could not be found is.
    let mut detail = format!("{} hook failed ({status})", handler.event.as_str());
    match &result.output {
        Some(output) if output.exit_code == Some(127) && !output.stderr.is_empty() => {
            if configured_program(&handler.command).as_deref() == Some(output.stderr.as_str()) {
                detail.push_str("; command not found: ");
                detail.push_str(&output.stderr);
            }
        }
        // Without a shell the program is the whole command.
        None if handler.args.is_some()
            && matches!(outcome, ToolOutcome::Error { code, .. } if code == "process_start_failed") =>
        {
            if let Some(name) = configured_program(&handler.command) {
                detail.push_str("; could not start: ");
                detail.push_str(&name);
            }
        }
        _ => {}
    }
    if parse_error != "hook process did not exit successfully" {
        detail.push_str("; ");
        detail.push_str(parse_error);
    }
    detail
}

/// The program a shell could not find, from the last "not found" line it printed.
fn missing_command(command: &str, stderr: &str) -> Option<String> {
    let configured = configured_program(command)?;
    let name = stderr.lines().rev().find_map(|line| {
        [": command not found", ": No such file or directory"]
            .iter()
            .find_map(|suffix| line.strip_suffix(suffix))?
            .rsplit(": ")
            .next()
    })?;
    // Cutting the line can drop the word that marks a secret, so all of stderr must be clean.
    (hooks::redact_sensitive_text(stderr) == stderr)
        .then(|| (name == configured).then_some(configured))
        .flatten()
}

/// The static executable at the start of a configured hook command.
fn configured_program(command: &str) -> Option<String> {
    let program = command.split_ascii_whitespace().next()?;
    let program = program
        .strip_prefix('\'')
        .and_then(|program| program.strip_suffix('\''))
        .or_else(|| {
            program
                .strip_prefix('"')
                .and_then(|program| program.strip_suffix('"'))
        })
        .unwrap_or(program);
    (program.len() <= 200
        && program
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-')))
    .then_some(program.to_owned())
}

impl Runtime {
    /// The seat's chat was cleared, so its next turn runs `SessionStart` as `clear`.
    pub(crate) fn end_hook_session(&self, seat: hull_core::SeatId) {
        if let Ok(mut sessions) = self.inner.session_starts.lock() {
            sessions.insert(seat, None);
        }
    }

    fn with_current_user_root(&self, mut paths: hooks::HookConfigPaths) -> hooks::HookConfigPaths {
        paths.user_root = self.inner.shell_environment.user_root();
        paths
    }

    pub(crate) fn hook_paths_for_project(
        &self,
        project: ProjectId,
    ) -> Option<hooks::HookConfigPaths> {
        let project_context = self
            .inner
            .project_host_contexts
            .read()
            .ok()
            .and_then(|contexts| contexts.get(&project).map(|context| context.hooks.clone()));
        if let Some(paths) = project_context {
            return Some(self.with_current_user_root(paths));
        }
        let paths = self.inner.hook_config_paths.as_ref()?;
        if !matches!(paths.scope, hooks::HookScope::Project { .. }) {
            return None;
        }
        match self
            .inner
            .host_project
            .lock()
            .ok()
            .and_then(|project| *project)
        {
            Some(host_project) if host_project != project => None,
            _ => Some(self.with_current_user_root(paths.clone())),
        }
    }

    pub(crate) fn hook_paths_for_run(
        &self,
        project: Option<ProjectId>,
    ) -> Option<hooks::HookConfigPaths> {
        match project {
            Some(project) => self.hook_paths_for_project(project),
            None => self
                .inner
                .hook_config_paths
                .as_ref()
                .filter(|paths| matches!(paths.scope, hooks::HookScope::Host { .. }))
                .cloned()
                .map(|paths| self.with_current_user_root(paths)),
        }
    }

    /// The hooks Hull would load before the project's next run, each file it reads them from and
    /// the problems found, read from disk now.
    ///
    /// # Errors
    /// Returns [`RuntimeError::ProjectRootChanged`] when the project is not open in this Runtime.
    pub async fn project_hooks(
        &self,
        project: ProjectId,
    ) -> Result<hooks::ProjectHooks, RuntimeError> {
        let paths = self
            .hook_paths_for_project(project)
            .ok_or(RuntimeError::ProjectRootChanged)?;
        let cache = self.inner.hook_config_cache.clone();
        self.blocking_call(move || {
            let config = cache
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .load(&paths);
            Ok(hooks::project_hooks(&paths, config))
        })
        .await
    }

    async fn load_hook_config(
        &self,
        paths: &hooks::HookConfigPaths,
        cancellation: CancellationToken,
    ) -> Result<hooks::HookConfig, RuntimeError> {
        let paths = paths.clone();
        let cache = self.inner.hook_config_cache.clone();
        tokio::select! {
            biased;
            () = cancellation.cancelled() => Err(RuntimeError::Provider(ProviderError::Cancelled)),
            config = self.blocking_call(move || {
                if let hooks::HookScope::Project { root } = &paths.scope {
                    hull_store::validate_project_root(root).map_err(|_| RuntimeError::ProjectRootChanged)?;
                }
                let mut config = cache.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?.load(&paths);
                config.handlers.retain(|handler| handler.disabled_by.is_none());
                Ok(config)
            }) => config,
        }
    }

    async fn persist_hook_config_diagnostics(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        diagnostics: Vec<hooks::HookDiagnostic>,
        session_start: bool,
    ) -> Result<Vec<Message>, RuntimeError> {
        let active = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&context.run)
            .cloned();
        if let Some(active) = &active {
            active
                .hook_diagnostics
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .retain(|previous| diagnostics.contains(previous));
        }
        let mut messages = Vec::new();
        // Hook events for a run are awaited serially by the generation loop. The lock is never
        // held over persistence, and a failed append is not recorded as delivered.
        for diagnostic in diagnostics {
            if let Some(active) = &active
                && active
                    .hook_diagnostics
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?
                    .contains(&diagnostic)
            {
                continue;
            }
            let message = if session_start {
                Message::new(
                    MessageId::new(),
                    Role::HookNote,
                    vec![ContentBlock::Text {
                        text: format!(
                            "Hook configuration diagnostic from {}: {}",
                            diagnostic.source,
                            diagnostic.issue.message()
                        ),
                    }],
                )
            } else {
                hook_diagnostic_message(&diagnostic.source.to_string(), diagnostic.issue.message())
            };
            self.persist_transcript(context.run, attempt, message.clone())
                .await?;
            if let Some(active) = &active {
                active
                    .hook_diagnostics
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?
                    .push(diagnostic);
            }
            messages.push(message);
        }
        Ok(messages)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep hook execution, cancellation checks, and pre-dispatch decisions in order."
    )]
    pub(super) async fn run_pre_tool_use_hooks(
        &self,
        spec: PreToolUseSpec<'_>,
    ) -> Result<Result<ToolCall, ToolOutcome>, RuntimeError> {
        let PreToolUseSpec {
            paths,
            context,
            attempt,
            schema,
            mut call,
            cancellation,
        } = spec;
        let config = self.load_hook_config(paths, cancellation.clone()).await?;
        self.persist_hook_config_diagnostics(context, attempt, config.diagnostics, false)
            .await?;
        let handlers = config
            .handlers
            .into_iter()
            .filter(|handler| handler.event == hooks::HookEvent::PreToolUse)
            .collect::<Vec<_>>();
        if handlers.is_empty() {
            return Ok(Ok(call));
        }
        let (folder, folders) = self.hook_folders(paths, context, &call).await;
        for handler in &handlers {
            for tool in tool_names::hook_tools(&call, &folder, &folders) {
                if !tool_hook_applies(handler, &call, &tool, &folder, &folders, paths) {
                    continue;
                }
                let (_, outcome, decision) = self
                    .execute_hook_handler(
                        HookExecutionSpec {
                            paths,
                            handler,
                            context,
                            attempt,
                            event_input: serde_json::json!({
                                "tool_name": &tool.name,
                                "tool_input": &tool.input,
                                "tool_use_id": call.id().to_string(),
                            }),
                        },
                        cancellation.clone(),
                        hooks::pre_tool_use_decision,
                    )
                    .await?;
                if cancellation.is_cancelled() {
                    return Ok(Err(ToolOutcome::Cancelled));
                }
                match decision {
                    Ok(hooks::BeforeDispatchDecision::Continue { .. }) => {}
                    Ok(hooks::BeforeDispatchDecision::Veto { reason }) => {
                        return Ok(Err(ToolOutcome::Denied {
                            reason: hooks::redact_sensitive_text(&reason),
                        }));
                    }
                    // A hook that echoes what it was given changes nothing.
                    Ok(hooks::BeforeDispatchDecision::Transform(input)) if input == tool.input => {}
                    Ok(hooks::BeforeDispatchDecision::Transform(input)) => {
                        let input = tool_names::hull_arguments(&call, &tool.input, input);
                        if !tool_schema::tool_arguments_match(schema, &input) {
                            return Ok(Err(ToolOutcome::Error {
                                    code: "invalid_hook_input".into(),
                                    message: "PreToolUse replacement input did not match the tool schema; tool was not dispatched".into(),
                                }));
                        }
                        let provider_call_id = call
                            .provider_call_id()
                            .cloned()
                            .ok_or(RuntimeError::InvalidToolArguments)?;
                        call = ToolCall::new(call.id(), call.name(), input)
                            .map_err(|_| RuntimeError::InvalidToolArguments)?
                            .with_provider_call_id(provider_call_id)
                            .with_provider_reasoning(call.provider_reasoning().to_vec());
                    }
                    // As in Claude Code, only a block stops the call; a failing hook is shown.
                    Err(reason) => {
                        self.report_hook_error(
                            context,
                            attempt,
                            handler,
                            &outcome,
                            reason,
                            &mut Vec::new(),
                        )
                        .await?;
                    }
                }
            }
        }
        Ok(Ok(call))
    }

    /// The folder the call's relative paths start from, and its project's folders.
    async fn hook_folders(
        &self,
        paths: &hooks::HookConfigPaths,
        context: &RunContext,
        call: &ToolCall,
    ) -> (PathBuf, ProjectFolders) {
        let target = call
            .arguments()
            .get("project_id")
            .and_then(|id| serde_json::from_value::<ProjectId>(id.clone()).ok())
            .or_else(|| context.project());
        if let Some(project) = target {
            if context.project() == Some(project) {
                if let Ok((folders, _)) = self.seat_folders(project, context.owner).await {
                    return (self.hook_cwd(paths, context).await, folders);
                }
            } else if let Ok(folders) = self.project_folders(project).await {
                return (folders.root().to_path_buf(), folders);
            }
        }
        let cwd = paths.cwd().to_path_buf();
        (cwd.clone(), ProjectFolders::new(cwd, Vec::new()))
    }

    /// A hook runs where its seat works: the project root, unless the seat moved.
    async fn hook_cwd(&self, paths: &hooks::HookConfigPaths, context: &RunContext) -> PathBuf {
        if let hooks::HookScope::Project { .. } = paths.scope
            && let Some(project) = context.project()
            && let Ok((_, folder)) = self
                .resolved_seat_working_directory(project, context.owner)
                .await
            // The seat's own folders are rooted at its worktree; compare with the project's.
            && let Ok(shared) = self.project_folders(project).await
            && folder != shared.root()
        {
            return folder;
        }
        paths.cwd().to_path_buf()
    }

    /// A failed hook is shown in the chat and decides nothing.
    async fn report_hook_error(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        handler: &hooks::HookHandler,
        outcome: &hooks::HookResult,
        reason: &str,
        visible_messages: &mut Vec<Message>,
    ) -> Result<(), RuntimeError> {
        let failure = hook_failure_detail(handler, outcome, reason);
        let message = hook_diagnostic_message(&handler.source.to_string(), &failure);
        self.persist_transcript(context.run, attempt, message.clone())
            .await?;
        visible_messages.push(message);
        Ok(())
    }

    #[tracing::instrument(
        name = "runtime.hook",
        skip_all,
        fields(
            run_id = %spec.context.run,
            attempt_id = %spec.attempt,
            hook_event = %spec.handler.event.as_str(),
            hook_source = %spec.handler.source,
            hook_order = spec.handler.order,
        )
    )]
    async fn execute_hook_handler<F, Output>(
        &self,
        spec: HookExecutionSpec<'_>,
        cancellation: CancellationToken,
        before_redaction: F,
    ) -> Result<(Vec<Message>, hooks::HookResult, Output), RuntimeError>
    where
        F: FnOnce(&hooks::HookResult) -> Output + Send,
        Output: Send,
    {
        let HookExecutionSpec {
            paths,
            handler,
            context,
            attempt,
            event_input,
        } = spec;
        let authority = match (&paths.scope, context.project()) {
            (hooks::HookScope::Host { .. }, None) => super::bounded_process::ProcessAuthority::Host,
            (hooks::HookScope::Project { .. }, Some(project)) => {
                super::bounded_process::ProcessAuthority::Project(project)
            }
            _ => return Err(RuntimeError::InvalidToolArguments),
        };
        if let hooks::HookScope::Project { root } = &paths.scope {
            let root = root.clone();
            self.blocking_call(move || {
                hull_store::validate_project_root(&root)
                    .map_err(|_| RuntimeError::ProjectRootChanged)
            })
            .await?;
        }
        // Every run initiator reaches this shared path. Startup does not wait for login-shell
        // capture, but hook commands must not use a guessed environment or skip a configured
        // veto while the bounded capture is still in progress.
        let environment = match self.shell_environment(&cancellation).await {
            Ok(environment) => environment,
            Err(_) if cancellation.is_cancelled() => {
                return Err(RuntimeError::Provider(ProviderError::Cancelled));
            }
            Err(error) => return Err(error),
        };
        let project_dir = paths.cwd().display().to_string();
        let mut environment = environment.values;
        environment.retain(|(name, _)| name != "CLAUDE_PROJECT_DIR");
        environment.push(("CLAUDE_PROJECT_DIR".into(), project_dir.clone().into()));
        let (executable, fixed_args) = match &handler.args {
            Some(args) => {
                let fill = |text: &str| text.replace("${CLAUDE_PROJECT_DIR}", &project_dir);
                (
                    PathBuf::from(fill(&handler.command)),
                    args.iter().map(|arg| fill(arg)).collect(),
                )
            }
            None => (
                PathBuf::from("/bin/sh"),
                vec!["-c".into(), handler.command.clone()],
            ),
        };
        let cwd = self.hook_cwd(paths, context).await;
        let invocation = Self::prepare_hook_invocation(&cwd, handler, context, event_input)?;
        self.persist_transcript(context.run, attempt, invocation.note.clone())
            .await?;
        // This host-built payload is already serialized in memory. Do not add a
        // separate fixed stdin ceiling to otherwise supported hook event input.
        let max_input_bytes = invocation.stdin.len();
        let config = ProcessRunConfig {
            authority,
            root: cwd,
            executable,
            fixed_args: fixed_args.into(),
            stdin_data: Some(invocation.stdin),
            timeout: Some(handler.timeout),
            environment,
            max_input_bytes,
            max_output_bytes: 64 * 1024,
        };
        if handler.background {
            // It outlives the run, and nothing it prints decides anything.
            let context = context.clone();
            tokio::spawn(async move {
                let (outcome, _) =
                    run_bounded_process(config, &context, CancellationToken::new(), None).await;
                tracing::info!(
                    outcome = tool_outcome_class(&outcome),
                    "background hook handler finished"
                );
            });
            let started = hooks::HookResult {
                outcome: ToolOutcome::Success {
                    content: Vec::new(),
                },
                output: Some(ProcessOutput {
                    exit_code: Some(0),
                    stdout: String::new(),
                    stderr: String::new(),
                }),
            };
            let parsed_output = before_redaction(&started);
            return Ok((vec![invocation.note], started, parsed_output));
        }
        let (outcome, output) = run_bounded_process(config, context, cancellation, None).await;
        let mut outcome = hooks::HookResult { outcome, output };
        let parsed_output = before_redaction(&outcome);
        if let Some(output) = &mut outcome.output {
            let text = format!("stdout:\n{}\nstderr:\n{}", output.stdout, output.stderr);
            if hooks::redact_sensitive_text(&text) != text {
                output.stdout = "[redacted sensitive hook output]".into();
            }
            // Keep only what names the failure; see `hook_failure_detail`.
            output.stderr = match output.exit_code {
                Some(127) => missing_command(&handler.command, &output.stderr).unwrap_or_default(),
                _ => String::new(),
            };
        }
        tracing::info!(
            outcome = tool_outcome_class(&outcome.outcome),
            "hook handler finished"
        );
        // Exit 2 is how these events block or answer back; the decision reports that, not a failure.
        if matches!(
            handler.event,
            hooks::HookEvent::UserPromptSubmit
                | hooks::HookEvent::PreToolUse
                | hooks::HookEvent::PostToolUse
                | hooks::HookEvent::Stop
        ) && outcome.blocked().is_some()
        {
            return Ok((vec![invocation.note], outcome, parsed_output));
        }
        let detail = if matches!(&outcome.outcome, ToolOutcome::Success { .. }) {
            "completed".to_owned()
        } else {
            hook_failure_detail(handler, &outcome, "hook process did not exit successfully")
        };
        let result = Message::from_text(
            Role::HookNote,
            format!("{}: {detail}", handler.event.as_str()),
        );
        self.persist_transcript(context.run, attempt, result.clone())
            .await?;
        Ok((vec![invocation.note, result], outcome, parsed_output))
    }

    fn prepare_hook_invocation(
        cwd: &Path,
        handler: &hooks::HookHandler,
        context: &RunContext,
        mut event_input: serde_json::Value,
    ) -> Result<PreparedHookInvocation, RuntimeError> {
        let object = event_input
            .as_object_mut()
            .ok_or(RuntimeError::CommandPayloadEncoding)?;
        object.insert(
            "session_id".into(),
            serde_json::Value::String(context.owner.to_string()),
        );
        object.insert(
            "cwd".into(),
            serde_json::Value::String(cwd.display().to_string()),
        );
        object.insert(
            "hook_event_name".into(),
            serde_json::Value::String(handler.event.as_str().to_owned()),
        );
        // Seats act without permission prompts.
        object.insert(
            "permission_mode".into(),
            serde_json::Value::String("bypassPermissions".into()),
        );
        let stdin = serde_json::to_string(&event_input)
            .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let note = Message::new(
            MessageId::new(),
            Role::HookNote,
            vec![ContentBlock::Text {
                text: format!(
                    "{}: started ({} #{})",
                    handler.event.as_str(),
                    handler.source,
                    handler.order
                ),
            }],
        );
        Ok(PreparedHookInvocation { note, stdin })
    }

    async fn persist_hook_completion(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        text: String,
    ) -> Result<(), RuntimeError> {
        let message = Message::from_text(Role::HookNote, text);
        self.persist_transcript(context.run, attempt, message)
            .await?;
        Ok(())
    }
}

/// A tool hook matches Claude Code's name or Hull's, then its `if` rule.
fn tool_hook_applies(
    handler: &hooks::HookHandler,
    call: &ToolCall,
    tool: &tool_names::HookTool,
    folder: &Path,
    folders: &ProjectFolders,
    paths: &hooks::HookConfigPaths,
) -> bool {
    let names = [tool.name.as_str(), call.name()];
    handler.matches(handler.event, &names)
        && handler.condition_allows(
            &names,
            &tool.input,
            folder,
            folders.root(),
            paths.user_root.as_deref(),
        )
}
