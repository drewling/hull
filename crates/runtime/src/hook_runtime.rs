use super::bounded_process::{ProcessRunConfig, run_bounded_process};
use super::{
    AttemptId, CancellationToken, CommandId, ContentBlock, ContentHash, EffectId, HashSet, Message,
    MessageId, PathBuf, PreToolUseSpec, ProviderError, Role, RunContext, Runtime, RuntimeError,
    Timestamp, ToolCall, ToolCallId, ToolOutcome, ToolResult, hook_diagnostic_message, hooks,
    project_shell_environment, tool_outcome_class, tool_schema,
};
use hull_store::ProjectOperationRef;

struct HookExecutionSpec<'a> {
    paths: &'a hooks::HookConfigPaths,
    handler: &'a hooks::HookHandler,
    context: &'a RunContext,
    attempt: AttemptId,
    event_input: serde_json::Value,
    operation: ProjectOperationRef,
}

struct PreparedHookInvocation {
    call_id: ToolCallId,
    effect_id: EffectId,
    call_message: Message,
    stdin: String,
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
            sequence,
            cancellation,
            operation,
        } = spec;
        let config = self.load_hook_config(paths, cancellation.clone()).await?;
        for diagnostic in config.diagnostics {
            let message = hook_diagnostic_message(diagnostic.source.label(), diagnostic.message);
            *sequence = sequence.saturating_add(1);
            self.persist_transcript(
                context.scope.project(),
                context.run,
                attempt,
                *sequence,
                message,
                context.owner,
                operation.clone(),
            )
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
        for handler in handlers {
            let input = serde_json::json!({
                "tool_name": call.name(),
                "tool_input": call.arguments(),
            });
            let (messages, outcome) = self
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: input,
                        operation: operation.clone(),
                    },
                    sequence,
                    cancellation.clone(),
                )
                .await?;
            let _ = messages;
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
                    return Ok(Err(ToolOutcome::Error {
                        code: "hook_failed".into(),
                        message: format!(
                            "PreToolUse hook failed: {reason}; tool was not dispatched"
                        ),
                    }));
                }
            }
        }
        Ok(Ok(call))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_user_prompt_submit_hooks(
        &self,
        paths: hooks::HookConfigPaths,
        context: &RunContext,
        attempt: AttemptId,
        mut sequence: u64,
        prompt: String,
        cancellation: CancellationToken,
        operation: ProjectOperationRef,
    ) -> Result<(Vec<Message>, hooks::BeforeDispatchDecision, u64), RuntimeError> {
        let config = self.load_hook_config(&paths, cancellation.clone()).await?;
        let mut transcript = Vec::new();
        for diagnostic in config.diagnostics {
            let message = hook_diagnostic_message(diagnostic.source.label(), diagnostic.message);
            sequence = sequence.saturating_add(1);
            self.persist_transcript(
                context.scope.project(),
                context.run,
                attempt,
                sequence,
                message.clone(),
                context.owner,
                operation.clone(),
            )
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
            let (mut messages, outcome) = self
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths: &paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: serde_json::json!({ "prompt": &prompt }),
                        operation: operation.clone(),
                    },
                    &mut sequence,
                    cancellation.clone(),
                )
                .await?;
            transcript.append(&mut messages);
            match hooks::user_prompt_submit_decision(&outcome) {
                Ok(hooks::BeforeDispatchDecision::Continue {
                    additional_context: Some(text),
                }) => {
                    contexts.push(hooks::redact_sensitive_text(&text));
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
                    let diagnostic = hook_diagnostic_message(handler.source.label(), reason);
                    sequence = sequence.saturating_add(1);
                    self.persist_transcript(
                        context.scope.project(),
                        context.run,
                        attempt,
                        sequence,
                        diagnostic.clone(),
                        context.owner,
                        operation.clone(),
                    )
                    .await?;
                    transcript.push(diagnostic);
                    self.persist_hook_completion(
                        context,
                        attempt,
                        &mut sequence,
                        "failed",
                        operation.clone(),
                    )
                    .await?;
                    return Err(RuntimeError::HookFailed);
                }
            }
        }
        let status = if veto.is_some() { "vetoed" } else { "accepted" };
        self.persist_hook_completion(context, attempt, &mut sequence, status, operation)
            .await?;
        let decision = match veto {
            Some(reason) => hooks::BeforeDispatchDecision::Veto { reason },
            None => hooks::BeforeDispatchDecision::Continue {
                additional_context: (!contexts.is_empty()).then(|| contexts.join("\n\n")),
            },
        };
        Ok((transcript, decision, sequence))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_post_tool_use_hooks(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        call: &ToolCall,
        tool_outcome: &ToolOutcome,
        sequence: &mut u64,
        cancellation: CancellationToken,
        operation: ProjectOperationRef,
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
                sequence,
                diagnostic.source.label(),
                diagnostic.message,
                &mut visible_messages,
                operation.clone(),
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
                        operation: operation.clone(),
                    },
                    sequence,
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
                    *sequence = sequence.saturating_add(1);
                    self.persist_transcript(
                        context.scope.project(),
                        context.run,
                        attempt,
                        *sequence,
                        message.clone(),
                        context.owner,
                        operation.clone(),
                    )
                    .await?;
                    visible_messages.push(message);
                }
                Ok(None) => {}
                Err(reason) => {
                    self.persist_hook_diagnostic(
                        context,
                        attempt,
                        sequence,
                        handler.source.label(),
                        reason,
                        &mut visible_messages,
                        operation.clone(),
                    )
                    .await?;
                }
            }
        }
        Ok(visible_messages)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_stop_hooks(
        &self,
        paths: &hooks::HookConfigPaths,
        context: &RunContext,
        attempt: AttemptId,
        event_input: serde_json::Value,
        sequence: &mut u64,
        cancellation: CancellationToken,
        operation: ProjectOperationRef,
    ) -> Result<Option<String>, RuntimeError> {
        let config = self.load_hook_config(paths, cancellation.clone()).await?;
        let mut visible_messages = Vec::new();
        for diagnostic in config.diagnostics {
            self.persist_hook_diagnostic(
                context,
                attempt,
                sequence,
                diagnostic.source.label(),
                diagnostic.message,
                &mut visible_messages,
                operation.clone(),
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
                        operation: operation.clone(),
                    },
                    sequence,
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
                        sequence,
                        handler.source.label(),
                        reason,
                        &mut visible_messages,
                        operation.clone(),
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
                    sequence,
                    "Stop hook",
                    "continuation was not admitted because the run was cancelled",
                    &mut visible_messages,
                    operation.clone(),
                )
                .await?;
                return Ok(None);
            }
            Ok(Some(reason))
        } else {
            Ok(None)
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn persist_hook_diagnostic(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        sequence: &mut u64,
        source: &'static str,
        reason: &'static str,
        visible_messages: &mut Vec<Message>,
        operation: ProjectOperationRef,
    ) -> Result<(), RuntimeError> {
        let message = hook_diagnostic_message(source, reason);
        *sequence = sequence.saturating_add(1);
        self.persist_transcript(
            context.scope.project(),
            context.run,
            attempt,
            *sequence,
            message.clone(),
            context.owner,
            operation,
        )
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
        sequence: &mut u64,
        cancellation: CancellationToken,
    ) -> Result<(Vec<Message>, ToolOutcome), RuntimeError> {
        let HookExecutionSpec {
            paths,
            handler,
            context,
            attempt,
            event_input,
            operation,
        } = spec;
        let invocation = Self::prepare_hook_invocation(paths, handler, context, event_input)?;
        self.record_hook_invocation(context, attempt, sequence, &invocation, operation.clone())
            .await?;
        let outcome = run_bounded_process(
            ProcessRunConfig {
                project: context.scope.project(),
                root: paths.project_root.clone(),
                executable: PathBuf::from("/bin/sh"),
                fixed_args: vec!["-c".into(), handler.command.clone()],
                stdin_data: Some(invocation.stdin),
                timeout: Some(handler.timeout),
                environment: project_shell_environment(std::env::vars_os()),
                max_input_bytes: 64 * 1024,
                max_output_bytes: 64 * 1024,
                capture_error_output: true,
            },
            context,
            cancellation,
        )
        .await;
        let outcome = hooks::redact_hook_outcome(outcome);
        tracing::info!(
            outcome = tool_outcome_class(&outcome),
            "hook handler finished"
        );
        let settled = outcome.clone();
        let effect_id = invocation.effect_id;
        let fence = context.owner;
        self.store_call(move |store| {
            store.settle_effect(CommandId::new(), effect_id, settled, fence)
        })
        .await
        .map_err(|_| RuntimeError::EffectOutcomeUncertain)?;
        let result = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                invocation.call_id,
                effect_id,
                outcome.clone(),
            ))],
        );
        *sequence = sequence.saturating_add(1);
        self.persist_transcript(
            context.scope.project(),
            context.run,
            attempt,
            *sequence,
            result.clone(),
            context.owner,
            operation,
        )
        .await?;
        Ok((vec![invocation.call_message, result], outcome))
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
        let call = ToolCall::new(
            call_id,
            format!("hull_hook.{}", handler.event.as_str()),
            serde_json::json!({
                "event": handler.event.as_str(), "source": handler.source.label(),
                "order": handler.order, "effect_id": effect_id.to_string(),
                "arguments_hash": command_hash.as_str(),
            }),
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
        sequence: &mut u64,
        invocation: &PreparedHookInvocation,
        operation: ProjectOperationRef,
    ) -> Result<(), RuntimeError> {
        *sequence = sequence.saturating_add(1);
        self.persist_transcript(
            context.scope.project(),
            context.run,
            attempt,
            *sequence,
            invocation.call_message.clone(),
            context.owner,
            operation.clone(),
        )
        .await?;
        let Some(ContentBlock::ToolCall(call)) = invocation.call_message.content().first() else {
            return Err(RuntimeError::CommandPayloadEncoding);
        };
        let arguments_hash = ContentHash::sha256(
            &serde_json::to_vec(call.arguments())
                .map_err(|_| RuntimeError::CommandPayloadEncoding)?,
        );
        let run = context.run;
        let fence = context.owner;
        let name = call.name().to_owned();
        let effect_id = invocation.effect_id;
        let call_id = invocation.call_id;
        let operation_for_intent = operation.clone();
        self.store_call(move |store| {
            store.record_effect_intent(
                CommandId::new(),
                run,
                attempt,
                effect_id,
                call_id,
                &name,
                arguments_hash,
                fence,
                &operation_for_intent,
            )
        })
        .await?;
        self.store_call(move |store| {
            store.validate_owner(fence, Timestamp::from_utc(chrono::Utc::now()))?;
            store.mark_effect_dispatched(CommandId::new(), effect_id, fence, &operation)
        })
        .await?;
        Ok(())
    }

    async fn persist_hook_completion(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        sequence: &mut u64,
        status: &str,
        operation: ProjectOperationRef,
    ) -> Result<(), RuntimeError> {
        *sequence = sequence.saturating_add(1);
        let message = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: format!("hull_hook.UserPromptSubmitComplete: {status}"),
            }],
        );
        self.persist_transcript(
            context.scope.project(),
            context.run,
            attempt,
            *sequence,
            message,
            context.owner,
            operation,
        )
        .await?;
        Ok(())
    }

    #[allow(
        clippy::too_many_lines,
        reason = "The ordered hook event persists invocation, effect, result, diagnostics, and context as one recovery-aware sequence."
    )]
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_session_start_hooks(
        &self,
        paths: hooks::HookConfigPaths,
        context: &RunContext,
        attempt: AttemptId,
        matcher: &str,
        mut sequence: u64,
        cancellation: CancellationToken,
        operation: ProjectOperationRef,
    ) -> Result<(Vec<Message>, u64), RuntimeError> {
        let config = self.load_hook_config(&paths, cancellation.clone()).await?;
        let mut transcript = Vec::new();
        for diagnostic in config.diagnostics {
            sequence = sequence.saturating_add(1);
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
            self.persist_transcript(
                context.scope.project(),
                context.run,
                attempt,
                sequence,
                message.clone(),
                context.owner,
                operation.clone(),
            )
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
            let call_id = ToolCallId::new();
            let effect_id = EffectId::new();
            let command_hash = ContentHash::sha256(handler.command.as_bytes());
            let input = serde_json::json!({
                "session_id": context.run.to_string(),
                "cwd": paths.project_root,
                "hook_event_name": hooks::HookEvent::SessionStart.as_str(),
                "source": handler.source.label(),
                "order": handler.order,
                "matcher": matcher,
            });
            let input_text =
                serde_json::to_string(&input).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
            let call = ToolCall::new(
                call_id,
                "hull_hook.SessionStart",
                serde_json::json!({
                    "event": "SessionStart",
                    "source": handler.source.label(),
                    "order": handler.order,
                    "effect_id": effect_id.to_string(),
                    "arguments_hash": command_hash.as_str(),
                }),
            )
            .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
            let call_message = Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::ToolCall(call.clone())],
            );
            sequence = sequence.saturating_add(1);
            self.persist_transcript(
                context.scope.project(),
                context.run,
                attempt,
                sequence,
                call_message.clone(),
                context.owner,
                operation.clone(),
            )
            .await?;
            let arguments_hash = ContentHash::sha256(
                &serde_json::to_vec(call.arguments())
                    .map_err(|_| RuntimeError::CommandPayloadEncoding)?,
            );
            let run = context.run;
            let fence = context.owner;
            let tool_name = call.name().to_owned();
            let operation_for_intent = operation.clone();
            self.store_call(move |store| {
                store.record_effect_intent(
                    CommandId::new(),
                    run,
                    attempt,
                    effect_id,
                    call_id,
                    &tool_name,
                    arguments_hash,
                    fence,
                    &operation_for_intent,
                )
            })
            .await?;
            let effect_for_dispatch = effect_id;
            let operation_for_dispatch = operation.clone();
            self.store_call(move |store| {
                store.validate_owner(fence, Timestamp::from_utc(chrono::Utc::now()))?;
                store.mark_effect_dispatched(
                    CommandId::new(),
                    effect_for_dispatch,
                    fence,
                    &operation_for_dispatch,
                )
            })
            .await?;

            let outcome = run_bounded_process(
                ProcessRunConfig {
                    project: context.scope.project(),
                    root: paths.project_root.clone(),
                    executable: PathBuf::from("/bin/sh"),
                    fixed_args: vec!["-c".to_owned(), handler.command],
                    stdin_data: Some(input_text),
                    timeout: Some(handler.timeout),
                    environment: project_shell_environment(std::env::vars_os()),
                    max_input_bytes: 64 * 1024,
                    max_output_bytes: 64 * 1024,
                    capture_error_output: true,
                },
                context,
                cancellation.clone(),
            )
            .await;
            let (additional_context, output_diagnostic) =
                match hooks::session_start_context(&outcome) {
                    Ok(context) => (
                        context.map(|text| hooks::redact_sensitive_text(&text)),
                        None,
                    ),
                    Err(message) => (None, Some(message)),
                };
            let outcome = hooks::redact_hook_outcome(outcome);
            let settled = outcome.clone();
            self.store_call(move |store| {
                store.settle_effect(CommandId::new(), effect_id, settled, fence)
            })
            .await
            .map_err(|_| RuntimeError::EffectOutcomeUncertain)?;

            let result_message = Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(ToolResult::new(
                    call_id,
                    effect_id,
                    outcome.clone(),
                ))],
            );
            sequence = sequence.saturating_add(1);
            self.persist_transcript(
                context.scope.project(),
                context.run,
                attempt,
                sequence,
                result_message.clone(),
                context.owner,
                operation.clone(),
            )
            .await?;
            transcript.push(call_message);
            transcript.push(result_message);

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
                sequence = sequence.saturating_add(1);
                self.persist_transcript(
                    context.scope.project(),
                    context.run,
                    attempt,
                    sequence,
                    diagnostic.clone(),
                    context.owner,
                    operation.clone(),
                )
                .await?;
                transcript.push(diagnostic);
            }

            if let Some(additional_context) = additional_context {
                let message = Message::new(
                    MessageId::new(),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: additional_context,
                    }],
                );
                sequence = sequence.saturating_add(1);
                self.persist_transcript(
                    context.scope.project(),
                    context.run,
                    attempt,
                    sequence,
                    message.clone(),
                    context.owner,
                    operation.clone(),
                )
                .await?;
                transcript.push(message);
            }
        }
        sequence = sequence.saturating_add(1);
        let completion = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: format!("hull_hook.SessionStartComplete: {handler_count} handler(s)"),
            }],
        );
        self.persist_transcript(
            context.scope.project(),
            context.run,
            attempt,
            sequence,
            completion,
            context.owner,
            operation,
        )
        .await?;
        Ok((transcript, sequence))
    }
}

pub(super) fn hook_audit_call_ids(messages: &[Message]) -> HashSet<ToolCallId> {
    messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call)
                if matches!(
                    call.name(),
                    "hull_hook.SessionStart"
                        | "hull_hook.UserPromptSubmit"
                        | "hull_hook.PreToolUse"
                ) =>
            {
                Some(call.id())
            }
            _ => None,
        })
        .collect()
}

pub(super) fn is_hook_audit_message(
    message: &Message,
    hook_call_ids: &HashSet<ToolCallId>,
) -> bool {
    match message.role() {
        Role::Assistant => message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolCall(call)
                if matches!(call.name(), "hull_hook.SessionStart" | "hull_hook.UserPromptSubmit" | "hull_hook.PreToolUse"))
        }),
        Role::Tool => message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if hook_call_ids.contains(&result.call_id()))
        }),
        Role::System => message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text.starts_with("hull_hook.SessionStartComplete:")
                    || text.starts_with("hull_hook.UserPromptSubmitComplete:"))
        }),
        Role::User => false,
    }
}
