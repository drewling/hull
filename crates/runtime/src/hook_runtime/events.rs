use super::{
    AttemptId, CancellationToken, ContentBlock, Message, MessageId, Role, RunContext, Runtime,
    RuntimeError, ToolCall, ToolOutcome, hook_diagnostic_message, hooks,
};
use super::{HookExecutionSpec, hook_failure_detail};

impl Runtime {
    pub(crate) async fn run_user_prompt_submit_hooks(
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
            let message = hook_diagnostic_message(diagnostic.source, diagnostic.message);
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
            if cancellation.is_cancelled() || matches!(outcome, ToolOutcome::Cancelled) {
                return Err(RuntimeError::Provider(
                    hull_providers::ProviderError::Cancelled,
                ));
            }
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
                    let diagnostic = hook_diagnostic_message(handler.source, &failure);
                    self.persist_transcript(context.run, attempt, diagnostic.clone())
                        .await?;
                    transcript.push(diagnostic);
                    self.persist_hook_completion(
                        context,
                        attempt,
                        "UserPromptSubmit: failed".into(),
                    )
                    .await?;
                    return Err(RuntimeError::HookFailed(failure));
                }
            }
        }
        let status = if veto.is_some() { "vetoed" } else { "accepted" };
        let decision = match veto {
            Some(reason) => hooks::BeforeDispatchDecision::Veto { reason },
            None => hooks::BeforeDispatchDecision::Continue {
                additional_context: (!contexts.is_empty()).then(|| contexts.join("\n\n")),
            },
        };
        if let Some(context_text) = decision.additional_context() {
            let message = Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: format!("Context from UserPromptSubmit hooks:\n{context_text}"),
                }],
            );
            self.persist_transcript(context.run, attempt, message.clone())
                .await?;
            transcript.push(message);
        }
        self.persist_hook_completion(context, attempt, format!("UserPromptSubmit: {status}"))
            .await?;
        Ok((transcript, decision))
    }

    pub(crate) async fn run_post_tool_use_hooks(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        call: &ToolCall,
        tool_outcome: &ToolOutcome,
        cancellation: CancellationToken,
    ) -> Result<Vec<Message>, RuntimeError> {
        let Some(paths) = self.hook_paths_for_run(context.project()) else {
            return Ok(Vec::new());
        };
        let config = self.load_hook_config(&paths, cancellation.clone()).await?;
        let mut visible_messages = Vec::new();
        for diagnostic in config.diagnostics {
            self.persist_hook_text(
                context,
                attempt,
                format!(
                    "Hook diagnostic from {}: {}",
                    diagnostic.source, diagnostic.message
                ),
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
                    self.persist_hook_text(
                        context,
                        attempt,
                        format!("Hook diagnostic from {}: {reason}", handler.source),
                        &mut visible_messages,
                    )
                    .await?;
                }
            }
        }
        Ok(visible_messages)
    }

    pub(crate) async fn run_stop_hooks(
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
            self.persist_hook_text(
                context,
                attempt,
                format!(
                    "Hook diagnostic from {}: {}",
                    diagnostic.source, diagnostic.message
                ),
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
                    self.persist_hook_text(
                        context,
                        attempt,
                        format!("Hook diagnostic from {}: {reason}", handler.source),
                        &mut visible_messages,
                    )
                    .await?;
                }
            }
        }
        if let Some(reason) = continuation {
            if cancellation.is_cancelled() {
                self.persist_hook_text(
                    context,
                    attempt,
                    "Hook diagnostic from Stop hook: continuation was not admitted because the run was cancelled".into(),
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

    pub(crate) async fn persist_hook_text(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        text: String,
        visible_messages: &mut Vec<Message>,
    ) -> Result<(), RuntimeError> {
        let message = Message::new(
            MessageId::new(),
            Role::HookNote,
            vec![ContentBlock::Text { text }],
        );
        self.persist_transcript(context.run, attempt, message.clone())
            .await?;
        visible_messages.push(message);
        Ok(())
    }

    pub(crate) async fn run_session_start_hooks(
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
            self.persist_hook_text(
                context,
                attempt,
                format!(
                    "Hook configuration diagnostic from {}: {}",
                    diagnostic.source, diagnostic.message
                ),
                &mut transcript,
            )
            .await?;
        }

        let mut handler_count = 0;
        for handler in config.handlers {
            if handler.event != hooks::HookEvent::SessionStart
                || handler.matcher.as_deref().unwrap_or(matcher) != matcher
            {
                continue;
            }
            handler_count += 1;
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
            match context_result {
                Ok(Some(text)) => {
                    let message = Message::new(
                        MessageId::new(),
                        Role::System,
                        vec![ContentBlock::Text {
                            text: format!("{}{text}", hooks::SESSION_START_CONTEXT_LABEL),
                        }],
                    );
                    self.persist_transcript(context.run, attempt, message.clone())
                        .await?;
                    transcript.push(message);
                }
                Ok(None) => {}
                Err(message) => {
                    self.persist_hook_text(
                        context,
                        attempt,
                        format!(
                            "SessionStart hook output from {}: {message}",
                            handler.source
                        ),
                        &mut transcript,
                    )
                    .await?
                }
            }
        }
        self.persist_hook_completion(
            context,
            attempt,
            format!("SessionStart: completed ({handler_count} handler(s))"),
        )
        .await?;
        Ok(transcript)
    }
}
