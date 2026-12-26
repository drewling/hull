use super::{
    AttemptId, CancellationToken, ContentBlock, Message, MessageId, Role, RunContext, Runtime,
    RuntimeError, ToolCall, ToolOutcome, hooks,
};
use super::{HookExecutionSpec, SessionContext, tool_hook_applies, tool_names};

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
        let mut transcript = self
            .persist_hook_config_diagnostics(context, attempt, config.diagnostics, false)
            .await?;
        let handlers = config
            .handlers
            .into_iter()
            .filter(|handler| handler.matches(hooks::HookEvent::UserPromptSubmit, &[]))
            .collect::<Vec<_>>();
        if handlers.is_empty() {
            return Ok((
                transcript,
                hooks::BeforeDispatchDecision::Continue {
                    additional_context: None,
                },
            ));
        }
        let mut contexts = Vec::new();
        let mut veto = None;
        for handler in handlers {
            let (mut messages, outcome, decision) = self
                .execute_hook_handler(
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
            if cancellation.is_cancelled() || matches!(outcome.outcome, ToolOutcome::Cancelled) {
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
                    self.report_hook_error(
                        context,
                        attempt,
                        &handler,
                        &outcome,
                        reason,
                        &mut transcript,
                    )
                    .await?;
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
            let message = Message::from_text(
                Role::System,
                format!("Context from UserPromptSubmit hooks:\n{context_text}"),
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
    ) -> Result<(Vec<Message>, bool), RuntimeError> {
        let Some(paths) = self.hook_paths_for_run(context.project()) else {
            return Ok((Vec::new(), true));
        };
        let config = self.load_hook_config(&paths, cancellation.clone()).await?;
        let mut visible_messages = self
            .persist_hook_config_diagnostics(context, attempt, config.diagnostics, false)
            .await?;
        let handlers = config
            .handlers
            .into_iter()
            .filter(|handler| handler.event == hooks::HookEvent::PostToolUse)
            .collect::<Vec<_>>();
        let mut succeeded = true;
        if handlers.is_empty() {
            return Ok((visible_messages, succeeded));
        }
        let (folder, folders) = self.hook_folders(&paths, context, call).await;
        let tools = tool_names::hook_tools(call, &folder, &folders);
        // Encoded once, and only when a handler will read it: a large result is not copied for nothing.
        let mut response = None;
        for mut handler in handlers {
            // Away triage waits for this call's hooks to succeed, so none may run unwatched.
            handler.background &= call.name() != "project.ask_user";
            for tool in &tools {
                if !tool_hook_applies(&handler, call, tool, &folder, &folders, &paths) {
                    continue;
                }
                let response = match &response {
                    Some(response) => response,
                    None => response.insert(
                        serde_json::to_value(tool_outcome)
                            .map_err(|_| RuntimeError::CommandPayloadEncoding)?,
                    ),
                };
                let event_input = serde_json::json!({
                    "tool_name": &tool.name,
                    "tool_input": &tool.input,
                    "tool_response": response,
                    "tool_use_id": call.id().to_string(),
                });
                let (_, outcome, feedback) = self
                    .execute_hook_handler(
                        HookExecutionSpec {
                            paths: &paths,
                            handler: &handler,
                            context,
                            attempt,
                            event_input,
                        },
                        cancellation.clone(),
                        hooks::post_tool_use_feedback,
                    )
                    .await?;
                succeeded &= matches!(outcome.outcome, ToolOutcome::Success { .. });
                match feedback {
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
                        succeeded = false;
                        self.report_hook_error(
                            context,
                            attempt,
                            &handler,
                            &outcome,
                            reason,
                            &mut visible_messages,
                        )
                        .await?;
                    }
                }
            }
        }
        Ok((visible_messages, succeeded))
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
        let mut visible_messages = self
            .persist_hook_config_diagnostics(context, attempt, config.diagnostics, false)
            .await?;
        let mut continuation = None;
        for handler in config
            .handlers
            .into_iter()
            .filter(|handler| handler.matches(hooks::HookEvent::Stop, &[]))
        {
            let (_, outcome, decision) = self
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: event_input.clone(),
                    },
                    cancellation.clone(),
                    hooks::stop_decision,
                )
                .await?;
            match decision {
                Ok(hooks::StopDecision::Complete) => {}
                Ok(hooks::StopDecision::Continue { reason }) => {
                    continuation.get_or_insert(reason);
                }
                Err(reason) => {
                    self.report_hook_error(
                        context,
                        attempt,
                        &handler,
                        &outcome,
                        reason,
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
        let message = Message::from_text(Role::HookNote, text);
        self.persist_transcript(context.run, attempt, message.clone())
            .await?;
        visible_messages.push(message);
        Ok(())
    }

    /// Runs `SessionStart` when the seat's chat starts, resumes, is cleared or is compacted,
    /// and repeats its context on the turns between.
    pub(crate) async fn run_session_start_hooks(
        &self,
        paths: hooks::HookConfigPaths,
        context: &RunContext,
        attempt: AttemptId,
        history: &[Message],
        cancellation: CancellationToken,
    ) -> Result<Vec<Message>, RuntimeError> {
        let config = self.load_hook_config(&paths, cancellation.clone()).await?;
        let mut transcript = self
            .persist_hook_config_diagnostics(context, attempt, config.diagnostics, true)
            .await?;

        let summary = history
            .iter()
            .rev()
            .find(|message| message.covered_up_to().is_some())
            .map(Message::id);
        let previous = self
            .inner
            .session_starts
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&context.owner)
            .cloned();
        let source = match &previous {
            None if history.is_empty() => Some("startup"),
            None => Some("resume"),
            Some(None) => Some("clear"),
            Some(Some(session)) if session.summary != summary => Some("compact"),
            Some(Some(_)) => None,
        };
        let mut handler_count = 0;
        let mut texts = previous
            .flatten()
            .filter(|_| source.is_none())
            .map(|session| session.texts)
            .unwrap_or_default();
        for handler in config.handlers {
            let Some(source) = source else {
                break;
            };
            if !handler.matches(hooks::HookEvent::SessionStart, &[source]) {
                continue;
            }
            handler_count += 1;
            let (messages, outcome, context_result) = self
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths: &paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: serde_json::json!({ "source": source }),
                    },
                    cancellation.clone(),
                    hooks::session_start_context,
                )
                .await?;
            transcript.extend(messages);
            match context_result {
                Ok(text) => texts.extend(text),
                Err(reason) => {
                    self.report_hook_error(
                        context,
                        attempt,
                        &handler,
                        &outcome,
                        reason,
                        &mut transcript,
                    )
                    .await?;
                }
            }
        }
        for text in &texts {
            let message = Message::from_text(
                Role::System,
                format!("{}{text}", hooks::SESSION_START_CONTEXT_LABEL),
            );
            self.persist_transcript(context.run, attempt, message.clone())
                .await?;
            transcript.push(message);
        }
        // A stopped run may not have heard every hook, so its next turn asks again.
        if !cancellation.is_cancelled() {
            self.inner
                .session_starts
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .insert(context.owner, Some(SessionContext { summary, texts }));
        }
        if handler_count > 0 {
            self.persist_hook_completion(
                context,
                attempt,
                format!("SessionStart: completed ({handler_count} handler(s))"),
            )
            .await?;
        }
        Ok(transcript)
    }
}
