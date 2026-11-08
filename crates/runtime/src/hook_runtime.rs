use std::{collections::HashMap, fmt::Write as _};

use super::bounded_process::{ProcessRunConfig, run_bounded_process_with_output};
use super::{
    AttemptId, CancellationToken, CommandId, ContentBlock, ContentHash, EffectId, Message,
    MessageId, PathBuf, PreToolUseSpec, ProviderError, Role, RunContext, Runtime, RuntimeError,
    ToolCall, ToolCallId, ToolOutcome, ToolResult, hook_diagnostic_message, hooks,
    project_shell_environment, tool_outcome_class, tool_schema,
};

mod audit;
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
    effect_id: EffectId,
    call_message: Message,
    stdin: String,
}

#[derive(Default)]
pub(super) struct PreToolUseRetryState {
    timed_out: HashMap<ContentHash, String>,
}

impl PreToolUseRetryState {
    fn key(call: &ToolCall, handlers: &[hooks::HookHandler]) -> Result<ContentHash, RuntimeError> {
        let handlers = handlers
            .iter()
            .map(|handler| {
                serde_json::json!({
                    "source": handler.source.label(),
                    "order": handler.order,
                    "matcher": handler.matcher,
                    "command": handler.command,
                    "timeout_nanos": handler.timeout.as_nanos().to_string(),
                })
            })
            .collect::<Vec<_>>();
        let identity = serde_json::json!({
            "tool_name": call.name(),
            "tool_input": call.arguments(),
            "handlers": handlers,
        });
        let bytes =
            serde_json::to_vec(&identity).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        Ok(ContentHash::sha256(&bytes))
    }
}

fn is_non_replayable_timeout(outcome: &ToolOutcome) -> bool {
    matches!(
        outcome,
        ToolOutcome::Unknown { reason }
            if reason.starts_with("process timed out and its effect is not replayable")
    )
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
        ToolOutcome::Unknown { reason } => ("status unknown".to_owned(), Some(reason.as_str())),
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
    if is_non_replayable_timeout(outcome) {
        let not_dispatched = match handler.event {
            hooks::HookEvent::UserPromptSubmit => Some("provider"),
            hooks::HookEvent::PreToolUse => Some("tool"),
            _ => None,
        };
        let detail = format!(
            "{} hook '{command}' timed out after {}s",
            handler.event.as_str(),
            handler.timeout.as_secs(),
        );
        return match not_dispatched {
            Some(target) => format!("{detail}; {target} was not dispatched"),
            None => detail,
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
        let _ = write!(detail, "; stderr: {stderr}");
    }
    if parse_error != "hook process did not exit successfully" {
        let _ = write!(detail, "; {parse_error}");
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
    ) -> Result<Result<ToolCall, PreToolUseRejection>, RuntimeError> {
        let PreToolUseSpec {
            paths,
            context,
            attempt,
            schema,
            mut call,
            cancellation,
            retry_state,
        } = spec;
        let config = self.load_hook_config(paths, cancellation.clone()).await?;
        for diagnostic in config.diagnostics {
            let message = hook_diagnostic_message(diagnostic.source.label(), diagnostic.message);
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
        let retry_key = PreToolUseRetryState::key(&call, &handlers)?;
        if let Some(message) = retry_state.timed_out.get(&retry_key) {
            if cancellation.is_cancelled() {
                return Ok(Err(PreToolUseRejection {
                    no_dispatch_outcome: hull_core::ToolCallNoDispatchOutcome::Cancelled,
                    outcome: ToolOutcome::Cancelled,
                }));
            }
            return Ok(Err(PreToolUseRejection {
                no_dispatch_outcome: hull_core::ToolCallNoDispatchOutcome::Error,
                outcome: ToolOutcome::Error {
                    code: "hook_failed".into(),
                    message: message.clone(),
                },
            }));
        }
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
                Err(RuntimeError::EffectOutcomeUncertain) if cancellation.is_cancelled() => {
                    return Ok(Err(PreToolUseRejection {
                        no_dispatch_outcome: hull_core::ToolCallNoDispatchOutcome::Cancelled,
                        outcome: ToolOutcome::Cancelled,
                    }));
                }
                Err(error) => return Err(error),
            };
            let _ = messages;
            if cancellation.is_cancelled() {
                return Ok(Err(PreToolUseRejection {
                    no_dispatch_outcome: hull_core::ToolCallNoDispatchOutcome::Cancelled,
                    outcome: ToolOutcome::Cancelled,
                }));
            }
            match hooks::pre_tool_use_decision(&outcome) {
                Ok(hooks::BeforeDispatchDecision::Continue { .. }) => {}
                Ok(hooks::BeforeDispatchDecision::Veto { reason }) => {
                    return Ok(Err(PreToolUseRejection {
                        no_dispatch_outcome: hull_core::ToolCallNoDispatchOutcome::Denied,
                        outcome: ToolOutcome::Denied {
                            reason: hooks::redact_sensitive_text(&reason),
                        },
                    }));
                }
                Ok(hooks::BeforeDispatchDecision::Transform(input)) => {
                    if !tool_schema::tool_arguments_match(schema, &input) {
                        return Ok(Err(PreToolUseRejection {
                            no_dispatch_outcome: hull_core::ToolCallNoDispatchOutcome::Error,
                            outcome: ToolOutcome::Error {
                                code: "invalid_hook_input".into(),
                                message: "PreToolUse replacement input did not match the tool schema; tool was not dispatched".into(),
                            },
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
                    let timed_out = is_non_replayable_timeout(&outcome);
                    let message = if timed_out {
                        hook_failure_detail(handler, &outcome, reason)
                    } else {
                        format!("PreToolUse hook failed: {reason}; tool was not dispatched")
                    };
                    if timed_out {
                        retry_state.timed_out.insert(retry_key, message.clone());
                    }
                    return Ok(Err(PreToolUseRejection {
                        no_dispatch_outcome: hull_core::ToolCallNoDispatchOutcome::Error,
                        outcome: ToolOutcome::Error {
                            code: "hook_failed".into(),
                            message,
                        },
                    }));
                }
            }
        }
        Ok(Ok(call))
    }

    pub(super) async fn run_user_prompt_submit_hooks(
        &self,
        paths: hooks::HookConfigPaths,
        context: &RunContext,
        attempt: AttemptId,
        prompt: String,
        cancellation: CancellationToken,
    ) -> Result<(Vec<Message>, hooks::BeforeDispatchDecision), RuntimeError> {
        let config = self.load_hook_config(&paths, cancellation.clone()).await?;
        let mut transcript = Vec::new();
        for diagnostic in config.diagnostics {
            let message = hook_diagnostic_message(diagnostic.source.label(), diagnostic.message);
            self.persist_transcript(context.run, attempt, message.clone())
                .await?;
            transcript.push(message);
        }
        let handlers = config
            .handlers
            .into_iter()
            .filter(|handler| {
                handler.event == hooks::HookEvent::UserPromptSubmit && handler.matcher.is_none()
            })
            .collect::<Vec<_>>();
        let mut contexts = Vec::new();
        let mut veto = None;
        for handler in handlers {
            let (mut messages, outcome, decision) = self
                .execute_hook_handler_with_output(
                    HookExecutionSpec {
                        paths: &paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: serde_json::json!({ "prompt": &prompt }),
                    },
                    cancellation.clone(),
                    hooks::user_prompt_submit_decision,
                )
                .await?;
            transcript.append(&mut messages);
            match decision {
                Ok(hooks::BeforeDispatchDecision::Continue {
                    additional_context: Some(text),
                }) => {
                    contexts.push(text);
                }
                Ok(
                    hooks::BeforeDispatchDecision::Continue {
                        additional_context: None,
                    }
                    | hooks::BeforeDispatchDecision::Transform(_),
                ) => {}
                Ok(hooks::BeforeDispatchDecision::Veto { reason }) => {
                    veto = Some(hooks::redact_sensitive_text(&reason));
                    break;
                }
                Err(reason) => {
                    let failure = hook_failure_detail(&handler, &outcome, reason);
                    let diagnostic = hook_diagnostic_message(handler.source.label(), &failure);
                    self.persist_transcript(context.run, attempt, diagnostic.clone())
                        .await?;
                    transcript.push(diagnostic);
                    self.persist_hook_completion(context, attempt, "failed")
                        .await?;
                    return Err(RuntimeError::HookFailed(failure));
                }
            }
        }
        let status = if veto.is_some() { "vetoed" } else { "accepted" };
        self.persist_hook_completion(context, attempt, status)
            .await?;
        let decision = match veto {
            Some(reason) => hooks::BeforeDispatchDecision::Veto { reason },
            None => hooks::BeforeDispatchDecision::Continue {
                additional_context: (!contexts.is_empty()).then(|| contexts.join("\n\n")),
            },
        };
        Ok((transcript, decision))
    }

    pub(super) async fn run_post_tool_use_hooks(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        call: &ToolCall,
        tool_outcome: &ToolOutcome,
        cancellation: CancellationToken,
    ) -> Result<Vec<Message>, RuntimeError> {
        let Some(paths) = self.hook_paths_for_project(context.scope.project()) else {
            return Ok(Vec::new());
        };
        let config = self.load_hook_config(&paths, cancellation.clone()).await?;
        let mut visible_messages = Vec::new();
        for diagnostic in config.diagnostics {
            self.persist_hook_diagnostic(
                context,
                attempt,
                diagnostic.source.label(),
                diagnostic.message,
                &mut visible_messages,
            )
            .await?;
        }
        let handlers = config.handlers.into_iter().filter(|handler| {
            handler.event == hooks::HookEvent::PostToolUse
                && handler
                    .matcher
                    .as_deref()
                    .is_none_or(|matcher| matcher == call.name())
        });
        let outcome =
            serde_json::to_value(tool_outcome).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        for handler in handlers {
            let event_input = serde_json::json!({
                "tool_name": call.name(),
                "tool_input": call.arguments(),
                "tool_result": outcome,
            });
            let (_, process_outcome) = self
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths: &paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input,
                    },
                    cancellation.clone(),
                )
                .await?;
            match hooks::post_tool_use_feedback(&process_outcome) {
                Ok(Some(feedback)) => {
                    let message = Message::new(
                        MessageId::new(),
                        Role::System,
                        vec![ContentBlock::Text {
                            text: format!(
                                "Feedback from PostToolUse hook for {}:\n{}",
                                call.name(),
                                hooks::redact_sensitive_text(&feedback)
                            ),
                        }],
                    );
                    self.persist_transcript(context.run, attempt, message.clone())
                        .await?;
                    visible_messages.push(message);
                }
                Ok(None) => {}
                Err(reason) => {
                    self.persist_hook_diagnostic(
                        context,
                        attempt,
                        handler.source.label(),
                        reason,
                        &mut visible_messages,
                    )
                    .await?;
                }
            }
        }
        Ok(visible_messages)
    }

    pub(super) async fn run_stop_hooks(
        &self,
        paths: &hooks::HookConfigPaths,
        context: &RunContext,
        attempt: AttemptId,
        event_input: serde_json::Value,
        cancellation: CancellationToken,
    ) -> Result<Option<String>, RuntimeError> {
        let config = self.load_hook_config(paths, cancellation.clone()).await?;
        let mut visible_messages = Vec::new();
        for diagnostic in config.diagnostics {
            self.persist_hook_diagnostic(
                context,
                attempt,
                diagnostic.source.label(),
                diagnostic.message,
                &mut visible_messages,
            )
            .await?;
        }
        let mut continuation = None;
        for handler in config
            .handlers
            .into_iter()
            .filter(|handler| handler.event == hooks::HookEvent::Stop)
        {
            let (_, outcome) = self
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: event_input.clone(),
                    },
                    cancellation.clone(),
                )
                .await?;
            match hooks::stop_decision(&outcome) {
                Ok(hooks::StopDecision::Complete) => {}
                Ok(hooks::StopDecision::Continue { reason }) => {
                    continuation.get_or_insert(reason);
                }
                Err(reason) => {
                    self.persist_hook_diagnostic(
                        context,
                        attempt,
                        handler.source.label(),
                        reason,
                        &mut visible_messages,
                    )
                    .await?;
                }
            }
        }
        if let Some(reason) = continuation {
            if cancellation.is_cancelled() {
                self.persist_hook_diagnostic(
                    context,
                    attempt,
                    "Stop hook",
                    "continuation was not admitted because the run was cancelled",
                    &mut visible_messages,
                )
                .await?;
                return Ok(None);
            }
            Ok(Some(reason))
        } else {
            Ok(None)
        }
    }

    pub(super) async fn persist_hook_diagnostic(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        source: &'static str,
        reason: &'static str,
        visible_messages: &mut Vec<Message>,
    ) -> Result<(), RuntimeError> {
        let message = hook_diagnostic_message(source, reason);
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
            hook_source = %spec.handler.source.label(),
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
        self.record_hook_invocation(context, attempt, &invocation)
            .await?;
        // This host-built payload is already serialized in memory. Do not add a
        // separate fixed stdin ceiling to otherwise supported hook event input.
        let max_input_bytes = invocation.stdin.len();
        let outcome = run_bounded_process_with_output(
            ProcessRunConfig {
                project: context.scope.project(),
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
        let settled = outcome.clone();
        let effect_id = invocation.effect_id;
        let owner = context.owner;
        self.store_call(move |store| {
            store.settle_effect(CommandId::new(), effect_id, settled, owner)
        })
        .await
        .map_err(|_| RuntimeError::EffectOutcomeUncertain)?;
        let result = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                invocation.call_id,
                Some(effect_id),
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
            serde_json::Value::String(handler.source.label().to_owned()),
        );
        object.insert("order".into(), serde_json::json!(handler.order));
        let stdin = serde_json::to_string(&event_input)
            .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let call_id = ToolCallId::new();
        let effect_id = EffectId::new();
        let command_hash = ContentHash::sha256(handler.command.as_bytes());
        let mut arguments = serde_json::json!({
            "event": handler.event.as_str(), "source": handler.source.label(),
            "order": handler.order, "effect_id": effect_id.to_string(),
            "arguments_hash": command_hash.as_str(),
        });
        if !matches!(
            handler.event,
            hooks::HookEvent::SessionStart | hooks::HookEvent::PreCompact
        ) {
            arguments["source_prefix_hash"] = event_input
                .get("source_prefix_hash")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
        }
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
            effect_id,
            call_message,
            stdin,
        })
    }

    async fn record_hook_invocation(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        invocation: &PreparedHookInvocation,
    ) -> Result<(), RuntimeError> {
        self.persist_transcript(context.run, attempt, invocation.call_message.clone())
            .await?;
        let Some(ContentBlock::ToolCall(call)) = invocation.call_message.content().first() else {
            return Err(RuntimeError::CommandPayloadEncoding);
        };
        let arguments_hash = ContentHash::sha256(
            &serde_json::to_vec(call.arguments())
                .map_err(|_| RuntimeError::CommandPayloadEncoding)?,
        );
        let run = context.run;
        let owner = context.owner;
        let name = call.name().to_owned();
        let effect_id = invocation.effect_id;
        let call_id = invocation.call_id;
        self.store_call(move |store| {
            store.record_effect_intent(
                CommandId::new(),
                run,
                attempt,
                effect_id,
                call_id,
                &name,
                arguments_hash,
                owner,
            )
        })
        .await?;
        self.store_call(move |store| {
            store.mark_effect_dispatched(CommandId::new(), effect_id, owner)
        })
        .await?;
        Ok(())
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

    #[allow(
        clippy::too_many_lines,
        reason = "Hook invocation, effect persistence, completion, and cancellation checks share one lifecycle."
    )]
    pub(super) async fn run_session_start_hooks(
        &self,
        paths: hooks::HookConfigPaths,
        context: &RunContext,
        attempt: AttemptId,
        matcher: &str,
        cancellation: CancellationToken,
    ) -> Result<Vec<Message>, RuntimeError> {
        let config = self.load_hook_config(&paths, cancellation.clone()).await?;
        let mut transcript = Vec::new();
        for diagnostic in config.diagnostics {
            let message = Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: format!(
                        "Hook configuration diagnostic from {}: {}",
                        diagnostic.source.label(),
                        diagnostic.message
                    ),
                }],
            );
            self.persist_transcript(context.run, attempt, message.clone())
                .await?;
            transcript.push(message);
        }

        let applicable = config
            .handlers
            .into_iter()
            .filter(|handler| {
                handler.event == hooks::HookEvent::SessionStart
                    && handler
                        .matcher
                        .as_deref()
                        .is_none_or(|configured| configured == matcher)
            })
            .collect::<Vec<_>>();
        let handler_count = applicable.len();
        for handler in applicable {
            let (messages, _, context_result) = self
                .execute_hook_handler_with_output(
                    HookExecutionSpec {
                        paths: &paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: serde_json::json!({ "matcher": matcher }),
                    },
                    cancellation.clone(),
                    hooks::session_start_context,
                )
                .await?;
            transcript.extend(messages);
            let (additional_context, output_diagnostic) = match context_result {
                Ok(context) => (context, None),
                Err(message) => (None, Some(message)),
            };

            if let Some(message) = output_diagnostic {
                let diagnostic = Message::new(
                    MessageId::new(),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: format!(
                            "SessionStart hook output from {}: {message}",
                            handler.source.label()
                        ),
                    }],
                );
                self.persist_transcript(context.run, attempt, diagnostic.clone())
                    .await?;
                transcript.push(diagnostic);
            }

            if let Some(additional_context) = additional_context {
                let message = Message::new(
                    MessageId::new(),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: format!("{}{additional_context}", hooks::SESSION_START_CONTEXT_LABEL),
                    }],
                );
                self.persist_transcript(context.run, attempt, message.clone())
                    .await?;
                transcript.push(message);
            }
        }
        let completion = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: format!("hull_hook.SessionStartComplete: {handler_count} handler(s)"),
            }],
        );
        self.persist_transcript(context.run, attempt, completion)
            .await?;
        Ok(transcript)
    }
}

pub(super) struct PreToolUseRejection {
    pub(super) no_dispatch_outcome: hull_core::ToolCallNoDispatchOutcome,
    pub(super) outcome: ToolOutcome,
}
