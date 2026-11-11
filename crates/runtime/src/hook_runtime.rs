use super::bounded_process::{ProcessRunConfig, run_bounded_process_with_output};
use super::{
    AttemptId, CancellationToken, ContentBlock, ContentHash, Message, MessageId, PathBuf,
    PreToolUseSpec, ProviderError, Role, RunContext, Runtime, RuntimeError, ToolCall, ToolCallId,
    ToolOutcome, ToolResult, hook_diagnostic_message, hooks, project_shell_environment,
    tool_outcome_class, tool_schema,
};

mod audit;
mod events;
mod precompact;
pub(super) use audit::{hook_audit_call_ids, is_hook_audit_message};
pub(super) use precompact::AutomaticCompactionHooks;

struct HookExecutionSpec<'a> {
    paths: &'a hooks::HookConfigPaths,
    handler: &'a hooks::HookHandler,
    context: &'a RunContext,
    attempt: AttemptId,
    event_input: serde_json::Value,
}

struct PreparedHookInvocation {
    call_id: ToolCallId,
    call_message: Message,
    stdin: String,
}

fn hook_failure_detail(
    handler: &hooks::HookHandler,
    outcome: &ToolOutcome,
    parse_error: &str,
) -> String {
    let (status, stderr) = match outcome {
        ToolOutcome::Error { code, message } => {
            let status = message
                .lines()
                .find_map(|line| line.strip_prefix("exit_status: "))
                .map_or_else(
                    || code.as_str().to_owned(),
                    |status| format!("exit {status}"),
                );
            let stderr = message
                .lines()
                .skip_while(|line| *line != "stderr:")
                .skip(1)
                .find(|line| !line.trim().is_empty());
            (status, stderr)
        }
        ToolOutcome::Success { .. } => ("exit 0".to_owned(), None),
        ToolOutcome::Denied { reason } => ("denied".to_owned(), Some(reason.as_str())),
        ToolOutcome::Cancelled => ("cancelled".to_owned(), None),
    };
    let command = hooks::redact_sensitive_text(&handler.command)
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(160)
        .collect::<String>();
    if matches!(outcome, ToolOutcome::Error { code, .. } if code == "process_timeout") {
        let detail = format!(
            "{} hook '{command}' timed out after {}s",
            handler.event.as_str(),
            handler.timeout.as_secs(),
        );
        return match handler.event {
            hooks::HookEvent::UserPromptSubmit => format!("{detail}; provider was not dispatched"),
            hooks::HookEvent::PreToolUse => format!("{detail}; tool was not dispatched"),
            _ => detail,
        };
    }
    let stderr = stderr
        .map(hooks::redact_sensitive_text)
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.chars().take(240).collect::<String>());
    let mut detail = format!(
        "{} hook '{command}' failed ({status})",
        handler.event.as_str()
    );
    if let Some(stderr) = stderr {
        detail.push_str("; stderr: ");
        detail.push_str(&stderr);
    }
    if parse_error != "hook process did not exit successfully" {
        detail.push_str("; ");
        detail.push_str(parse_error);
    }
    detail
}

impl Runtime {
    async fn load_hook_config(
        &self,
        paths: &hooks::HookConfigPaths,
        cancellation: CancellationToken,
    ) -> Result<hooks::HookConfig, RuntimeError> {
        let user_data_dir = paths.user_data_dir.clone();
        let project_root = paths.project_root.clone();
        tokio::select! {
            biased;
            () = cancellation.cancelled() => Err(RuntimeError::Provider(ProviderError::Cancelled)),
            config = self.blocking_call(move || {
                Ok(hooks::load_hook_config(&user_data_dir, &project_root))
            }) => config,
        }
    }

    #[allow(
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
        for diagnostic in config.diagnostics {
            let message = hook_diagnostic_message(diagnostic.source, diagnostic.message);
            self.persist_transcript(context.run, attempt, message)
                .await?;
        }
        let handlers = config
            .handlers
            .into_iter()
            .filter(|handler| {
                handler.event == hooks::HookEvent::PreToolUse
                    && handler
                        .matcher
                        .as_deref()
                        .is_none_or(|matcher| matcher == call.name())
            })
            .collect::<Vec<_>>();
        for handler in &handlers {
            let input = serde_json::json!({
                "tool_name": call.name(),
                "tool_input": call.arguments(),
            });
            let handler_result = self
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths,
                        handler,
                        context,
                        attempt,
                        event_input: input,
                    },
                    cancellation.clone(),
                )
                .await;
            let (messages, outcome) = match handler_result {
                Ok(result) => result,
                Err(error) => return Err(error),
            };
            let _ = messages;
            if cancellation.is_cancelled() {
                return Ok(Err(ToolOutcome::Cancelled));
            }
            match hooks::pre_tool_use_decision(&outcome) {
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
                        .with_provider_call_id(provider_call_id);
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
    ) -> Result<(Vec<Message>, ToolOutcome), RuntimeError> {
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
    ) -> Result<(Vec<Message>, ToolOutcome, Output), RuntimeError>
    where
        F: FnOnce(&ToolOutcome) -> Output + Send,
        Output: Send,
    {
        let HookExecutionSpec {
            paths,
            handler,
            context,
            attempt,
            event_input,
        } = spec;
        let invocation = Self::prepare_hook_invocation(paths, handler, context, event_input)?;
        self.persist_transcript(context.run, attempt, invocation.call_message.clone())
            .await?;
        // This host-built payload is already serialized in memory. Do not add a
        // separate fixed stdin ceiling to otherwise supported hook event input.
        let max_input_bytes = invocation.stdin.len();
        let outcome = run_bounded_process_with_output(
            ProcessRunConfig {
                project: crate::tools::project_of(context)?,
                root: paths.project_root.clone(),
                executable: PathBuf::from("/bin/sh"),
                fixed_args: vec!["-c".into(), handler.command.clone()].into(),
                stdin_data: Some(invocation.stdin),
                timeout: Some(handler.timeout),
                environment: project_shell_environment(std::env::vars_os()),
                max_input_bytes,
                max_output_bytes: 64 * 1024,
                capture_error_output: true,
            },
            context,
            cancellation,
            None,
        )
        .await;
        let parsed_output = before_redaction(&outcome);
        let outcome = hooks::redact_hook_outcome(outcome);
        tracing::info!(
            outcome = tool_outcome_class(&outcome),
            "hook handler finished"
        );
        let result = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                invocation.call_id,
                outcome.clone(),
            ))],
        );
        self.persist_transcript(context.run, attempt, result.clone())
            .await?;
        Ok((
            vec![invocation.call_message, result],
            outcome,
            parsed_output,
        ))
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
            serde_json::Value::String(paths.project_root.display().to_string()),
        );
        object.insert(
            "hook_event_name".into(),
            serde_json::Value::String(handler.event.as_str().to_owned()),
        );
        object.insert(
            "source".into(),
            serde_json::Value::String(handler.source.to_owned()),
        );
        object.insert("order".into(), serde_json::json!(handler.order));
        let stdin = serde_json::to_string(&event_input)
            .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let call_id = ToolCallId::new();
        let command_hash = ContentHash::sha256(handler.command.as_bytes());
        let arguments = serde_json::json!({
            "event": handler.event.as_str(),
            "source": handler.source,
            "order": handler.order,
            "arguments_hash": command_hash.as_str(),
        });
        let call = ToolCall::new(
            call_id,
            format!("hull_hook.{}", handler.event.as_str()),
            arguments,
        )
        .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let call_message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        );
        Ok(PreparedHookInvocation {
            call_id,
            call_message,
            stdin,
        })
    }

    async fn persist_hook_completion(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        status: &str,
    ) -> Result<(), RuntimeError> {
        let message = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: format!("hull_hook.UserPromptSubmitComplete: {status}"),
            }],
        );
        self.persist_transcript(context.run, attempt, message)
            .await?;
        Ok(())
    }
}
