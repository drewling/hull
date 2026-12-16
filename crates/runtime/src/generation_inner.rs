use super::{
    ContentBlock, Message, MessageId, NativeSearchContext, ProviderError, Role, RunState, Runtime,
    RuntimeError, SeatTurnLimit, ToolOutcome, ToolResult, context_compaction,
    generation_activation, generation_finalization, generation_payload, hook_runtime, hooks,
    loop_stop, prompt_context, turn_loop,
};
use crate::provider_usage::ResponseSource;

mod context;
mod fallback;
mod model_call;
mod response;
mod setup;
mod tool_turn;

impl Runtime {
    #[expect(
        clippy::too_many_lines,
        reason = "Generation lifecycle ordering remains centralized while route preparation and admission are extracted as phases."
    )]
    #[tracing::instrument(
        name = "runtime.run",
        skip_all,
        fields(
            run_id = %input.run,
            task_id = ?input.work.map(|(_, task)| task),
            project_id = ?input.project(),
            seat_id = %input.owner,
            route_id = ?input.route_id,
        )
    )]
    pub(super) async fn generate_inner(
        &self,
        input: generation_payload::GenerateInnerInput,
        terminal: &mut Option<RunState>,
        active_run: &crate::ActiveRun,
    ) -> Result<(), RuntimeError> {
        if active_run.cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(ProviderError::Cancelled));
        }
        let mut activation = *super::generation_admission::prepare(self, input, active_run).await?;
        let (prompt_messages, prompt_error) = if activation.cancellation.is_cancelled() {
            (
                Vec::new(),
                Some(RuntimeError::Provider(ProviderError::Cancelled)),
            )
        } else {
            match prompt_context::prepare_generation_instructions(self, &mut activation).await {
                Ok(messages) => (messages, None),
                Err(error) => (Vec::new(), Some(error)),
            }
        };
        let (prompt_veto, mut pre_dispatch_error) = if prompt_error.is_some() {
            (None, prompt_error)
        } else {
            match setup::prepare(self, &mut activation).await {
                Ok(result) => result,
                Err(error) => (None, Some(error)),
            }
        };
        let generation_activation::GenerationActivation {
            mut attempt,
            scope,
            messages,
            max_output_tokens,
            effort,
            mut route,
            mut provider,
            mut fallbacks,
            context,
            transcript_history,
            mut prior_chat_history,
            prior_transcript_sequence,
            default_system_message,
            cancellation,
        } = activation;

        let run = context.run;
        let owner = context.owner;
        let task = context.task();
        let mut max_turns_stop_requested = false;
        {
            let project = context.project();
            let mut pre_dispatch_error = pre_dispatch_error.take();
            let mut prepared = match setup::prepare_tool_schemas(self, project, None).await {
                Ok(prepared) => prepared,
                Err(error) => {
                    pre_dispatch_error.get_or_insert(error);
                    setup::PreparedTools::default()
                }
            };
            let context::RouteContext {
                mut conversation,
                raw_projected_transcript,
                projected_transcript,
            } = context::prepare_route_context(
                &prompt_messages,
                &prior_chat_history,
                &messages,
                &transcript_history,
            );
            let mut transcript_sequence = prior_transcript_sequence;
            let mut compaction_hooks = hook_runtime::AutomaticCompactionHooks::default();
            let configured_limit = if pre_dispatch_error.is_some() {
                SeatTurnLimit::Unlimited
            } else {
                match self
                    .store_call(move |store| store.seat_turn_limit(owner))
                    .await
                {
                    Ok(limit) => limit.unwrap_or(SeatTurnLimit::Unlimited),
                    Err(error) => {
                        pre_dispatch_error.get_or_insert(error);
                        SeatTurnLimit::Unlimited
                    }
                }
            };
            let turn_limit = match configured_limit {
                SeatTurnLimit::Limited(limit) => Some(limit),
                SeatTurnLimit::Unlimited => None,
            };
            let mut turn_loop = turn_loop::TurnLoop::new(turn_limit);
            let mut final_text = String::new();
            let mut final_reasoning = String::new();
            let mut yielding_for_reply = false;
            let mut delivered_answer = None;
            let mut claimed_updates = Vec::new();
            let mut handoff = crate::tools::messaging::Handoff::default();
            let mut provider_error = None;
            let mut context_window_retry_used = false;
            let mut context_window_retry_pending = false;
            let mut context_window_retry_original = None;
            let mut retry_call_kind = None;
            let mut final_landing = false;
            // Context size the provider reported for the latest response, when it reported one.
            let mut last_context_tokens: Option<u64> = None;
            let mut stop_continuation: Option<(MessageId, Vec<Message>)> = None;
            let mut awaiting_user_answer = false;
            let generation_result: Result<(), RuntimeError> = if let Some(error) =
                pre_dispatch_error.take()
            {
                Err(error)
            } else {
                async {
                let mut images = self.load_history_attachments(&mut prior_chat_history).await?;
                conversation.insert(0, default_system_message.clone());
                let (mut protected_context, mut compaction_history) = context::prepare_compaction_context(
                    &conversation,
                    &projected_transcript,
                    &prior_chat_history,
                    &raw_projected_transcript,
                );
                // Later tool rows belong after this turn's input, not before it as prior history.
                let mut current_transcript_ids: std::collections::HashSet<_> = raw_projected_transcript
                    .iter()
                    .map(hull_core::Message::id)
                    .collect();
                // `compaction_history` and `conversation` carry the history from here; each of these
                // is another full copy of it that every concurrent seat would otherwise keep.
                drop((transcript_history, raw_projected_transcript, projected_transcript, prior_chat_history));
                let mut todo_nudge = None;
                let mut plan_watch = crate::todo::PlanWatch::new(self, project);

                // A `/skill` word loads that skill once, as a tool call of its own, before the
                // model's first call. The user's message stays exactly as typed.
                let mut invoked_skill_turn = match messages
                    .iter()
                    .rev()
                    .find(|message| message.role() == Role::User)
                    .map(Message::content)
                {
                    Some(content) if prepared.schemas.iter().any(|tool| tool.name == "skill") => {
                        match crate::message_helpers::typed_text_with_attachments(content) {
                            Some((text, _)) => {
                                self.invoked_skill(project, text).await.and_then(skill_load_turn)
                            }
                            None => None,
                        }
                    }
                    _ => None,
                };
                if let Some(reason) = &prompt_veto {
                    let notice = RuntimeError::PromptBlocked(reason.clone());
                    final_text = notice.to_string();
                    // A blocked assignment stays unresolved; a blocked chat prompt just shows the notice.
                    return if task.is_some() {
                        Err(notice)
                    } else {
                        Ok(())
                    };
                }
                let mut finishing = false;
                'generation_turns: loop {
                    if cancellation.is_cancelled() {
                        break;
                    }
                    // Saving an urgent interruption and claiming ordinary delivery share this
                    // boundary. Once held, no late interruption can be claimed behind a call.
                    let mut steering = active_run.steering_gate.lock().await;
                    if cancellation.is_cancelled() {
                        break;
                    }
                    // A checked handoff may finish during a later call, including the final draft.
                    let checked = if project.is_some() {
                        self.queued_teammate_tasks((project, owner))?
                    } else {
                        handoff.checked_results.clone()
                    };
                    let incoming = match self.store_call(move |store| store.claim_run_replies(run,attempt,&checked)).await {
                        Ok(replies) => replies,
                        Err(error) => {
                            provider_error = Some(error);
                            break;
                        }
                    };
                    let automatic: &[Message] = if project.is_some() {
                        claimed_updates.extend(incoming.iter().map(Message::id));
                        incoming.as_slice()
                    } else {
                        &[]
                    };
                    let steered = match self.claim_steered_messages(run, (project, owner), task, automatic).await {
                        Ok(steered) => steered,
                        Err(error) => {
                            provider_error = Some(error);
                            break;
                        }
                    };
                    if finishing && incoming.is_empty() && steered.is_empty()
                    {
                        *steering = false;
                        break;
                    }
                    drop(steering);
                    if finishing {
                        // Keep the draft in model history only, before the replies that superseded it.
                        let draft = Message::new(MessageId::new(), Role::Assistant,
                            vec![ContentBlock::Text {text: std::mem::take(&mut final_text)}]);
                        current_transcript_ids.insert(draft.id());
                        compaction_history.push(draft);
                        final_reasoning.clear();
                        turn_loop.record_tool_round();
                        finishing = false;
                    }
                    if !incoming.is_empty() || !steered.is_empty() {
                        delivered_answer = None;
                    }
                    for message in steered.into_iter().chain(incoming) {
                        transcript_sequence = transcript_sequence.saturating_add(1);
                        current_transcript_ids.insert(message.id());
                        compaction_history.push(message);
                    }
                    let usage_source = ResponseSource {
                        run,
                        attempt,
                        seat: owner,
                        scope,
                        provider: &provider.name,
                        model: &route.model,
                    };
                    let final_landing_turn = std::mem::take(&mut final_landing);
                    let call_kind = if final_landing_turn {
                        turn_loop::CallKind::Landing
                    } else {
                        retry_call_kind
                            .take()
                            .unwrap_or_else(|| turn_loop.next_call())
                    };
                    if call_kind == turn_loop::CallKind::Stop {
                        provider_error = Some(RuntimeError::ToolRoundLimit);
                        break;
                    }
                    // The reminder is optional context: read the plan once, then again only after a
                    // save; a failed read drops the reminder rather than ending unrelated work.
                    if call_kind == turn_loop::CallKind::ToolEnabled
                        && !cancellation.is_cancelled()
                        && plan_watch.take_stale()
                    {
                        match self.unfinished_todo_nudge(project, owner).await {
                            Ok(nudge) if !cancellation.is_cancelled() => {
                                let anchor = todo_nudge.take().map(|(_, anchor)| anchor).or_else(|| {
                                    conversation.last().map(hull_core::Message::id)
                                });
                                todo_nudge = nudge.zip(anchor);
                            }
                            Ok(_) => {}
                            Err(error) => {
                                tracing::warn!(%error, "saved work plan unreadable; continuing without its reminder");
                                todo_nudge = None;
                                plan_watch.mark_stale();
                            }
                        }
                    }
                    let call_tools = if call_kind == turn_loop::CallKind::Landing {
                        std::sync::Arc::default()
                    } else {
                        prepared.schemas.clone()
                    };
                    let mut compaction_applied = false;
                    // Counting and dispatch share these validated bytes; later rounds reuse what an
                    // earlier round already read and re-read only newly added attachments.
                    'prepare_compaction: {
                    let compaction_limits = context_compaction::CompactionLimits::new(
                        self.route_model_limits(&route).await,
                        max_output_tokens,
                    );
                    let effective_history =
                        context_compaction::covered_summary_projection(&compaction_history);
                    let prompt_history = effective_history;
                    let full_projection = context_compaction::complete_projection(
                        &protected_context,
                        &prompt_history,
                        &messages,
                        &current_transcript_ids,
                        todo_nudge.as_ref().map(|(nudge, anchor)| (nudge, *anchor)),
                        stop_continuation.as_ref(),
                    );
                    conversation = full_projection;
                    images = self.load_image_attachments(&conversation, &images).await?;
                    let has_existing_summary = prompt_history
                        .iter()
                        .any(|message| message.covered_up_to().is_some());
                    // A recent provider-reported size far below the limit makes the count request
                    // pure latency; a context-window failure still forces a count and compaction.
                    let request_count = if !context_window_retry_pending
                        && last_context_tokens
                            .is_some_and(|tokens| compaction_limits.clearly_fits(tokens))
                    {
                        None
                    } else {
                        context_compaction::count_request_input(
                            context_compaction::CountRequest {
                                adapter: provider.adapter.clone(),
                                route: route.clone(),
                                messages: conversation.clone(),
                                tools: call_tools.clone(),
                                max_output_tokens,
                                effort: effort.clone(),
                                images: images.clone(),
                            },
                            cancellation.clone(),
                        )
                        .await?
                    };
                    let Some(prompt_tokens) = request_count else {
                        // No complete provider count is available for this exact request shape.
                        // Preserve history and let the ordinary request report its own outcome.
                        break 'prepare_compaction;
                    };
                    compaction_applied = has_existing_summary
                        && !compaction_limits.budget(prompt_tokens).needs_compaction;
                    if (compaction_limits.budget(prompt_tokens).needs_compaction
                        || context_window_retry_pending)
                        && !compaction_applied
                    {
                            let split = context_compaction::split_for_compaction(
                                context_compaction::SplitRequest {
                                    count: context_compaction::CountRequest {
                                        adapter: provider.adapter.clone(),
                                        route: route.clone(),
                                        messages: Vec::new(),
                                        tools: call_tools.clone(),
                                        max_output_tokens,
                                        effort: effort.clone(),
                                        images: images.clone(),
                                    },
                                    protected_context: protected_context.iter()
                                        .chain(stop_continuation.iter().flat_map(|(_, pair)| pair))
                                        .cloned()
                                        .collect(),
                                    history: compaction_history.clone(),
                                    prompt_history: prompt_history.to_vec(),
                                    recent_token_target: compaction_limits.recent_target,
                                },
                                cancellation.clone(),
                            )
                            .await?;
                            let Some((source_prefix, recent)) = split else {
                                break 'prepare_compaction;
                            };
                            if source_prefix.is_empty() {
                                provider_error = Some(RuntimeError::PromptExceedsBudget {
                                    prompt_tokens,
                                    budget_tokens: compaction_limits.input_limit(),
                                });
                                break 'generation_turns;
                            }
                            let mut summary_source = source_prefix.clone();
                            context_compaction::prune_old_tool_outputs(&mut summary_source);
                            let what_to_keep = compaction_hooks
                                .prepare(
                                    self,
                                    &context,
                                    attempt,
                                    &source_prefix,
                                    cancellation.clone(),
                                )
                                .await?;
                            let summary_result = self
                                .summarize_history_prefix(context_compaction::SummaryRequest {
                                    run,
                                    attempt,
                                    route: route.clone(),
                                    adapter: provider.adapter.clone(),
                                    older: summary_source,
                                    limits: compaction_limits,
                                    effort: effort.clone(),
                                    what_to_keep,
                                    cancellation: cancellation.clone(),
                                    dispatch_context: (project, owner),
                                })
                                .await;
                            let (summary, summary_usage) = match summary_result {
                                Ok(result) => result,
                                Err(failure) => {
                                    let context_compaction::SummaryFailure { error, usage } =
                                        *failure;
                                    if usage.is_some() {
                                        self.record_response_usage(usage_source, usage).await;
                                    }
                                    let retry_original = matches!(
                                        &error,
                                        RuntimeError::ContextCompactionUnavailable
                                    ) || matches!(
                                        &error,
                                        RuntimeError::Provider(provider_error)
                                            if matches!(provider_error.failure_kind(),
                                                hull_providers::FailureKind::UnsupportedCapability
                                                    | hull_providers::FailureKind::Transient)
                                    );
                                    if retry_original {
                                        break 'prepare_compaction;
                                    }
                                    provider_error = Some(error);
                                    break 'generation_turns;
                                }
                            };
                            self.record_response_usage(usage_source, summary_usage).await;

                            let covered_through = source_prefix
                                .last()
                                .map(Message::id)
                                .ok_or(RuntimeError::ContextWindowExceeded)?;
                            let summary_message = summary.with_covered_up_to(covered_through);
                            let compacted_history = std::iter::once(summary_message.clone())
                                .chain(recent)
                                .collect::<Vec<_>>();
                            let compacted = context_compaction::complete_projection(
                                &protected_context,
                                &compacted_history,
                                &messages,
                                &current_transcript_ids,
                                todo_nudge.as_ref().map(|(nudge, anchor)| (nudge, *anchor)),
                                stop_continuation.as_ref(),
                            );
                            let compacted_count = context_compaction::count_request_input(
                                context_compaction::CountRequest {
                                    adapter: provider.adapter.clone(),
                                    route: route.clone(),
                                    messages: compacted.clone(),
                                    tools: call_tools.clone(),
                                    max_output_tokens,
                                    effort: effort.clone(),
                                    images: images.clone(),
                                },
                                cancellation.clone(),
                            )
                            .await?;
                            let Some(compacted_count) = compacted_count else {
                                break 'prepare_compaction;
                            };
                            if compaction_limits.budget(compacted_count).needs_compaction {
                                provider_error = Some(RuntimeError::PromptExceedsBudget {
                                    prompt_tokens: compacted_count,
                                    budget_tokens: compaction_limits.input_limit(),
                                });
                                break 'generation_turns;
                            }
                            let persist_result = self.persist_transcript(
                                run,
                                attempt,
                                summary_message.clone(),
                            )
                            .await;
                            if let Err(error) = persist_result {
                                if matches!(
                                    &error,
                                    RuntimeError::ArtifactWrite
                                        | RuntimeError::ArtifactWriteCause(_)
                                ) {
                                    break 'prepare_compaction;
                                }
                                return Err(error);
                            }
                            transcript_sequence = transcript_sequence.saturating_add(1);
                            compaction_history.push(summary_message.clone());
                            conversation = compacted;
                            compaction_applied = true;
                    }
                    }
                    if context_window_retry_pending {
                        if compaction_applied {
                            context_window_retry_pending = false;
                            context_window_retry_original = None;
                        } else {
                            provider_error = Some(context_window_retry_original.take().unwrap_or(
                                RuntimeError::ContextWindowExceeded,
                            ));
                            break 'generation_turns;
                        }
                    }
                    let request_tool_names = call_tools
                        .iter()
                        .map(|tool| tool.name.clone())
                        .collect::<Vec<_>>();
                    let invoked_skill_turn = invoked_skill_turn
                        .take()
                        .filter(|_| call_kind == turn_loop::CallKind::ToolEnabled);
                    let mut turn = if let Some(turn) = invoked_skill_turn {
                        turn
                    } else { match model_call::run(
                        self,
                        model_call::ProviderCallInput {
                            context: &context,
                            attempt,
                            route: &route,
                            adapter: &provider.adapter,
                            conversation: &conversation,
                            tools: &call_tools,
                            images: &images,
                            max_output_tokens,
                            effort: effort.clone(),
                            cancellation: &cancellation,
                            call_kind,
                            usage_source,
                        },
                        model_call::ProviderCallState {
                            final_text: &mut final_text,
                            final_reasoning: &mut final_reasoning,
                            context_window_retry_used: &mut context_window_retry_used,
                            context_window_retry_pending: &mut context_window_retry_pending,
                            context_window_retry_original: &mut context_window_retry_original,
                            retry_call_kind: &mut retry_call_kind,
                        },
                    )
                    .await
                    {
                        model_call::ProviderCallOutcome::Turn(turn) => {
                            if let Some(usage) = &turn.tokens {
                                last_context_tokens = Some(
                                    usage.input
                                        + usage.cache_read.unwrap_or(0)
                                        + usage.cache_write.unwrap_or(0)
                                        + usage.output,
                                );
                            }
                            turn
                        }
                        model_call::ProviderCallOutcome::Retry => {
                            final_landing = final_landing_turn;
                            continue 'generation_turns;
                        }
                        model_call::ProviderCallOutcome::Failed { error, activity_started } => {
                            if !activity_started
                                && !cancellation.is_cancelled()
                                && let RuntimeError::Provider(provider_failure) = &error
                                && (matches!(provider_failure.failure_kind(),
                                        hull_providers::FailureKind::RateLimited
                                            | hull_providers::FailureKind::Transient)
                                    || matches!(provider_failure, ProviderError::MaxTokens { .. }))
                                && let Some((next_route, next_provider)) = fallbacks.next()
                            {
                                if cancellation.is_cancelled() {
                                    provider_error = Some(RuntimeError::Provider(ProviderError::Cancelled));
                                    break;
                                }
                                attempt = fallback::advance(
                                    self, run, &route, &next_route,
                                    crate::provider_error_class::provider_error_class(provider_failure),
                                ).await?;
                                transcript_sequence = transcript_sequence.saturating_add(1);
                                route = next_route;
                                provider = next_provider;
                                context_window_retry_used = false;
                                context_window_retry_pending = false;
                                context_window_retry_original = None;
                                retry_call_kind = Some(call_kind);
                                final_landing = final_landing_turn;
                                continue 'generation_turns;
                            }
                            // Out of output tokens after tool work: one text-only turn over the
                            // saved results. The cut-off tool call never completed, so it is dropped.
                            if call_kind == turn_loop::CallKind::ToolEnabled
                                && turn_loop.current_tool_round() > 1
                                && !cancellation.is_cancelled()
                                && matches!(&error, RuntimeError::Provider(ProviderError::MaxTokens { .. }))
                            {
                                let note = Message::new(
                                    MessageId::new(),
                                    Role::System,
                                    vec![ContentBlock::Text {
                                        text: "Your last response stopped at the output limit, and no tool call in it ran. Tools are now unavailable. Using the tool results above, reply briefly: give the answer if the evidence supports it, otherwise say what finished and what is still missing.".into(),
                                    }],
                                );
                                transcript_sequence = transcript_sequence.saturating_add(1);
                                self.persist_transcript(run, attempt, note.clone()).await?;
                                compaction_history.push(note.clone());
                                current_transcript_ids.insert(note.id());
                                conversation.push(note);
                                final_landing = true;
                                continue 'generation_turns;
                            }
                            provider_error = Some(error);
                            break;
                        }
                    } };
                    // A blank close after a final send uses the text that actually reached the recipient.
                    if let Some(answer) = delivered_answer.take()
                        && turn.tool_calls.is_empty() && turn.text.trim().is_empty()
                    {
                        turn.text = answer;
                    }
                    if call_kind == turn_loop::CallKind::Landing || turn.tool_calls.is_empty() {
                        match response::run(
                            self,
                            response::ProviderResponseInput {
                                turn,
                                call_kind,
                                final_landing_turn,
                                attempt,
                                context: &context,
                                cancellation: &cancellation,
                            },
                            response::ProviderResponseState {
                                transcript_sequence: &mut transcript_sequence,
                                conversation: &conversation,
                                final_text: &mut final_text,
                                final_reasoning: &mut final_reasoning,
                                max_turns_stop_requested: &mut max_turns_stop_requested,
                                provider_error: &mut provider_error,
                                stop_continuation: &mut stop_continuation,
                                turn_loop: &mut turn_loop,
                            },
                        )
                        .await?
                        {
                            response::ProviderResponseAction::Continue => {
                                continue 'generation_turns;
                            }
                            response::ProviderResponseAction::Stop => {
                                if call_kind != turn_loop::CallKind::ToolEnabled || !turn_loop.can_reserve_continuation_round() {
                                    break;
                                }
                                finishing = true;
                                continue 'generation_turns;
                            }
                        }
                    }
                    // Both can add, remove or toggle MCP servers, so the next request must list the new tools.
                    let refresh_tools = turn
                        .tool_calls
                        .iter()
                        .any(|call| matches!(call.name(), "code_mode" | "mcp_servers"));
                    let should_stop_generation = tool_turn::run(
                        self,
                        tool_turn::ToolTurnInput {
                            turn,
                            attempt,
                            context: &context,
                            provider_adapter: &provider.adapter,
                            route: &route,
                            request_tool_names: &request_tool_names,
                            code_tools: &prepared.code_tools,
                            cancellation: &cancellation,
                        },
                        tool_turn::ToolTurnState {
                            transcript_sequence: &mut transcript_sequence,
                            compaction_history: &mut compaction_history,
                            current_transcript_ids: &mut current_transcript_ids,
                            conversation: &mut conversation,
                            provider_error: &mut provider_error,
                            awaiting_user_answer: &mut awaiting_user_answer,
                            final_text: &mut final_text,
                            final_reasoning: &mut final_reasoning,
                            yielding_for_reply: &mut yielding_for_reply,
                            delivered_answer: &mut delivered_answer,
                            handoff: &mut handoff,
                            protected_context: &mut protected_context,
                            turn_loop: &mut turn_loop,
                        },
                    )
                    .await?;
                    if should_stop_generation {
                        break 'generation_turns;
                    }
                    if refresh_tools {
                        prepared =
                            setup::prepare_tool_schemas(self, project, Some(&prepared)).await?;
                    }
                }
                Ok(())
                }
                .await
            };
            if let Err(error) = generation_result {
                provider_error = Some(error);
            }
            let provider_cancelled = matches!(
                provider_error.as_ref(),
                Some(RuntimeError::Provider(ProviderError::Cancelled))
            );
            let cancelled = cancellation.is_cancelled();
            let was_cancelled = cancelled || provider_cancelled;
            let mut completed = provider_error.is_none();
            let mut finalization_error = None;
            let mut final_assistant_message = None;
            let mut source_work_evidence = None;
            // A failed run publishes no partial answer, except the notice for a blocked prompt and
            // the closing summary of a run stopped at its turn limit; a blank answer is saved only for a run that completed.
            let prompt_blocked = matches!(provider_error, Some(RuntimeError::PromptBlocked(_)));
            if (completed && !was_cancelled && !yielding_for_reply)
                || (!final_text.is_empty()
                    && (was_cancelled || prompt_blocked || max_turns_stop_requested))
            {
                let message = Message::new(
                    MessageId::new(),
                    Role::Assistant,
                    vec![ContentBlock::Text {
                        text: final_text.clone(),
                    }],
                )
                .with_reasoning_summary(&final_reasoning);
                match self.persist_transcript(run, attempt, message.clone()).await {
                    Ok(()) => final_assistant_message = Some(message),
                    Err(error) => {
                        completed = false;
                        finalization_error = Some(error);
                    }
                }
            }
            if completed
                && finalization_error.is_none()
                && !was_cancelled
                && !max_turns_stop_requested
                && !awaiting_user_answer
                && !cancellation.is_cancelled()
                && let Some(message) = final_assistant_message
                && let (Some(project), Some(task)) = (project, task)
            {
                match generation_finalization::source_work_to_complete(
                    self, project, task, run, attempt, owner,
                )
                .await
                {
                    // An explicit completion leaves nothing to complete, and a reply that came back
                    // needs no acknowledgement, so a blank final answer only fails work the run
                    // never finished.
                    Ok(Some(_))
                        if final_text.trim().is_empty()
                            && !matches!(
                                self.store_call(move |store| {
                                    store.reply_needs_no_answer(task, owner)
                                })
                                .await,
                                Ok(true)
                            ) =>
                    {
                        completed = false;
                        finalization_error.get_or_insert(RuntimeError::EmptyResponse);
                    }
                    Ok(Some(_)) => match self
                        .write_work_evidence_artifact(project, run, &message)
                        .await
                    {
                        Ok(evidence) => source_work_evidence = Some((task, evidence)),
                        Err(error) => {
                            completed = false;
                            finalization_error.get_or_insert(error);
                        }
                    },
                    Ok(None) => {}
                    Err(error) => {
                        completed = false;
                        finalization_error.get_or_insert(error);
                    }
                }
            }

            // A cancellation may arrive while the last assistant message or evidence is saved.
            let was_cancelled = was_cancelled || cancellation.is_cancelled();
            let mut terminal_state = None;
            let mut claimed_tasks = Vec::new();
            if max_turns_stop_requested
                && !awaiting_user_answer
                && !was_cancelled
                && let Some(scope) = scope
            {
                let stop = loop_stop::max_turns(scope, run, attempt, owner);
                let decision = stop.decision.id;
                let changes = self.inner.changes.clone();
                match self
                    .store_call(move |store| {
                        store.stop_run_with_decision(stop)?;
                        drop(changes.send(crate::RuntimeChange::Data {
                            project,
                            decision: Some(decision),
                        }));
                        drop(changes.send(crate::RuntimeChange::Run(crate::RunChange {
                            project,
                            owner,
                            run,
                            state: None,
                        })));
                        Ok(())
                    })
                    .await
                {
                    Ok(()) => {
                        terminal_state = Some(RunState::Interrupted);
                    }
                    Err(error) => {
                        finalization_error.get_or_insert(error);
                    }
                }
            } else {
                let mut state = if was_cancelled {
                    RunState::Cancelled
                } else if completed && finalization_error.is_none() {
                    RunState::Completed
                } else {
                    RunState::Failed
                };
                if state == RunState::Completed && !claimed_updates.is_empty() {
                    match self
                        .store_call(move |store| store.claimed_project_tasks(run, owner))
                        .await
                    {
                        Ok(tasks) => claimed_tasks = tasks,
                        Err(error) => {
                            state = RunState::Failed;
                            finalization_error.get_or_insert(error);
                        }
                    }
                }
                let error = (state == RunState::Failed)
                    .then(|| {
                        generation_finalization::failure_detail(
                            provider_error.as_ref().or(finalization_error.as_ref()),
                        )
                    })
                    .flatten();
                terminal_state = Some(state);
                let completes_work = source_work_evidence.is_some();
                let mut persist_error = generation_finalization::persist_terminal_state(
                    self,
                    &context,
                    state,
                    error,
                    source_work_evidence,
                )
                .await;
                if completes_work && let Some(error) = persist_error.take() {
                    // Nothing was written, so end the run as failed rather than leave it running.
                    terminal_state = Some(RunState::Failed);
                    persist_error = generation_finalization::persist_terminal_state(
                        self,
                        &context,
                        RunState::Failed,
                        generation_finalization::failure_detail(Some(&error)),
                        None,
                    )
                    .await;
                    finalization_error.get_or_insert(error);
                }
                if let Some(error) = persist_error {
                    terminal_state = None;
                    finalization_error.get_or_insert(error);
                }
            }
            *terminal = terminal_state;
            if matches!(
                terminal_state,
                Some(RunState::Cancelled | RunState::Failed | RunState::Interrupted)
            ) && !claimed_updates.is_empty()
            {
                // Terminal cleanup releases claims. Stop-seat deletes them, so only requeue
                // surviving messages as their own tasks. Never restart the interrupted run.
                let pending = self
                    .store_call(move |store| store.pending_messages(project))
                    .await?;
                for message in pending {
                    if claimed_updates.contains(&message.id) {
                        self.spawn_delivery(message);
                    }
                }
            }
            if terminal_state == Some(RunState::Completed)
                && let Some(project) = project
            {
                for task in claimed_tasks {
                    self.send_final_answer(crate::tools::messaging::FinalAnswer {
                        run,
                        project,
                        task,
                        seat: owner,
                    })
                    .await;
                }
            }
            if let Some(error) = finalization_error {
                return Err(error);
            }
            if was_cancelled {
                return Err(RuntimeError::Provider(ProviderError::Cancelled));
            }
            if let Some(error) = provider_error {
                return Err(error);
            }
            Ok(())
        }
    }
}

fn skill_load_turn(name: String) -> Option<crate::provider_stream::ProviderTurn> {
    let id = hull_core::ToolCallId::new();
    let provider_id =
        hull_core::ProviderCallId::new(format!("call_{}", id.as_uuid().simple())).ok()?;
    let call = hull_core::ToolCall::new(id, "skill", serde_json::json!({ "name": name }))
        .ok()?
        .with_provider_call_id(provider_id);
    Some(crate::provider_stream::ProviderTurn {
        text: String::new(),
        reasoning: String::new(),
        tokens: None,
        tool_calls: vec![call],
        unrequested_tool_calls: Vec::new(),
        activity_started: true,
    })
}
