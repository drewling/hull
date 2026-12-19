use super::bounded_process::{ProcessRunConfig, run_bounded_process};
use super::{
    AttemptId, CancellationToken, ContentBlock, Message, MessageId, PathBuf, PreToolUseSpec,
    ProjectId, ProviderError, Role, RunContext, Runtime, RuntimeError, ToolCall, ToolOutcome,
    hook_diagnostic_message, hooks, tool_outcome_class, tool_schema,
};

mod events;
mod precompact;
pub(super) use precompact::AutomaticCompactionHooks;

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
        let detail = format!(
            "{} hook timed out after {}s",
            handler.event.as_str(),
            handler.timeout.as_secs(),
        );
        return match handler.event {
            hooks::HookEvent::UserPromptSubmit => format!("{detail}; provider was not dispatched"),
            hooks::HookEvent::PreToolUse => format!("{detail}; tool was not dispatched"),
            _ => detail,
        };
    }
    // Commands and stderr can contain credentials in arbitrary formats, so neither is persisted.
    let mut detail = format!("{} hook failed ({status})", handler.event.as_str());
    if parse_error != "hook process did not exit successfully" {
        detail.push_str("; ");
        detail.push_str(parse_error);
    }
    detail
}

impl Runtime {
    fn with_current_user_root(&self, mut paths: hooks::HookConfigPaths) -> hooks::HookConfigPaths {
        paths.user_root = self
            .inner
            .shell_environment
            .current()
            .and_then(|environment| environment.user_root().map(PathBuf::from));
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
                Ok(cache.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?.load(&paths))
            }) => config,
        }
    }

    async fn persist_hook_config_diagnostics(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        mut diagnostics: Vec<hooks::HookDiagnostic>,
        session_start: bool,
    ) -> Result<Vec<Message>, RuntimeError> {
        // Settings files are often shared with Claude Code, so a matcher only it uses is listed in
        // Settings instead of noted in every turn.
        diagnostics.retain(|diagnostic| diagnostic.issue != hooks::HookIssue::UnsupportedMatcher);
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
            .filter(|handler| handler.matches(hooks::HookEvent::PreToolUse, Some(call.name())))
            .collect::<Vec<_>>();
        for handler in &handlers {
            let input = serde_json::json!({
                "tool_name": call.name(),
                "tool_input": call.arguments(),
            });
            let (_, outcome, decision) = self
                .execute_hook_handler_with_output(
                    HookExecutionSpec {
                        paths,
                        handler,
                        context,
                        attempt,
                        event_input: input,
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
                Ok(hooks::BeforeDispatchDecision::Transform(input)) => {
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
                Err(reason) => {
                    let message = hook_failure_detail(handler, &outcome, reason);
                    return Ok(Err(ToolOutcome::Error {
                        code: "hook_failed".into(),
                        message,
                    }));
                }
            }
        }
        Ok(Ok(call))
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
    async fn execute_hook_handler(
        &self,
        spec: HookExecutionSpec<'_>,
        cancellation: CancellationToken,
    ) -> Result<(Vec<Message>, hooks::HookResult), RuntimeError> {
        let (messages, outcome, ()) = self
            .execute_hook_handler_with_output(spec, cancellation, |_| ())
            .await?;
        Ok((messages, outcome))
    }

    async fn execute_hook_handler_with_output<F, Output>(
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
        if !self
            .inner
            .shell_environment
            .wait_for_capture(&cancellation)
            .await
        {
            return Err(RuntimeError::Provider(ProviderError::Cancelled));
        }
        let environment = self
            .inner
            .shell_environment
            .current()
            .ok_or(RuntimeError::LoginShellEnvironment("not configured"))?
            .values
            .clone();
        let invocation = Self::prepare_hook_invocation(paths, handler, context, event_input)?;
        self.persist_transcript(context.run, attempt, invocation.note.clone())
            .await?;
        // This host-built payload is already serialized in memory. Do not add a
        // separate fixed stdin ceiling to otherwise supported hook event input.
        let max_input_bytes = invocation.stdin.len();
        let (outcome, output) = run_bounded_process(
            ProcessRunConfig {
                authority,
                root: paths.cwd().to_path_buf(),
                executable: PathBuf::from("/bin/sh"),
                fixed_args: vec!["-c".into(), handler.command.clone()].into(),
                stdin_data: Some(invocation.stdin),
                timeout: Some(handler.timeout),
                environment,
                max_input_bytes,
                max_output_bytes: 64 * 1024,
            },
            context,
            cancellation,
            None,
        )
        .await;
        let mut outcome = hooks::HookResult { outcome, output };
        let parsed_output = before_redaction(&outcome);
        if let Some(output) = &mut outcome.output {
            let text = format!("stdout:\n{}\nstderr:\n{}", output.stdout, output.stderr);
            if hooks::redact_sensitive_text(&text) != text {
                output.stdout = "[redacted sensitive hook output]".into();
            }
            output.stderr.clear();
        }
        tracing::info!(
            outcome = tool_outcome_class(&outcome.outcome),
            "hook handler finished"
        );
        // Exit 2 is how a prompt or tool hook blocks; its decision reports that, not a failure.
        if matches!(
            handler.event,
            hooks::HookEvent::UserPromptSubmit | hooks::HookEvent::PreToolUse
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
        paths: &hooks::HookConfigPaths,
        handler: &hooks::HookHandler,
        context: &RunContext,
        mut event_input: serde_json::Value,
    ) -> Result<PreparedHookInvocation, RuntimeError> {
        let object = event_input
            .as_object_mut()
            .ok_or(RuntimeError::CommandPayloadEncoding)?;
        object.insert(
            "session_id".into(),
            serde_json::Value::String(context.run.to_string()),
        );
        object.insert(
            "cwd".into(),
            serde_json::Value::String(paths.cwd().display().to_string()),
        );
        object.insert(
            "hook_event_name".into(),
            serde_json::Value::String(handler.event.as_str().to_owned()),
        );
        object.insert(
            "source".into(),
            serde_json::Value::String(handler.source.to_string()),
        );
        object.insert("order".into(), serde_json::json!(handler.order));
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
