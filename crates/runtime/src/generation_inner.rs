use super::{
    ContentBlock, Message, MessageId, NativeSearchContext, ProviderError, Role, RunState, Runtime,
    RuntimeError, SeatTurnLimit, ToolOutcome, ToolResult, context_compaction,
    generation_activation, generation_finalization, generation_payload, hook_runtime, hooks,
    loop_stop, prompt_context, turn_loop,
};
use crate::{provider_usage::ResponseSource, request_images::KeepAttachments};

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
        // The user's own turn, or one nobody asked for, has no requester to answer.
        let answers_own_task = input.wake_admission.is_some()
            || input
                .pending_message
                .as_ref()
                .is_some_and(|message| message.user_message.is_none());
        let mut activation = *super::generation_admission::prepare(self, input, active_run).await?;
        let mut prompt_layers = Vec::new();
        let prompt = async {
            if activation.cancellation.is_cancelled() {
                return Err(RuntimeError::Provider(ProviderError::Cancelled));
            }
            prompt_layers =
                prompt_context::prepare_generation_instructions(self, &mut activation).await?;
            setup::prepare(self, &mut activation).await
        }
        .await;
        let generation_activation::GenerationActivation {
            mut attempt,
            scope,
            messages,
            mut max_output_tokens,
            mut effort,
            mut route,
            mut provider,
            mut fallbacks,
            context,
            transcript_history,
            mut prior_chat_history,
            default_system_message,
            cancellation,
        } = activation;

        let run = context.run;
        let owner = context.owner;
        let task = context.task();
        let mut max_turns_stop_requested = false;
        {
            let project = context.project();
            let mut final_text = String::new();
            let mut final_reasoning = String::new();
            let mut yielding_for_reply = false;
            let mut delivered_answer = None;
            let mut claimed_updates = Vec::new();
            let mut provider_error = None;
            let mut context_window_retry_used = false;
            let mut context_window_retry_pending = false;
            let mut context_window_retry_original = None;
            let mut retry_call_kind = None;
            let mut connection_retries = 0;
            let mut recovery_started = None;
            let mut failed_connections = std::collections::HashSet::new();
            let mut final_landing = false;
            // Context size the provider reported for the latest response, when it reported one.
            let mut last_context_tokens: Option<u64> = None;
            let mut stop_continuation: Option<(MessageId, Vec<Message>)> = None;
            let mut awaiting_user_answer = false;
            let mut answer_requested = false;
            let generation_result: Result<(), RuntimeError> = async {
                if let Some(reason) = prompt? {
                    let notice = RuntimeError::PromptBlocked(reason);
                    final_text = notice.to_string();
                    // A blocked assignment stays unresolved. A direct chat shows the notice.
                    return if task.is_some() { Err(notice) } else { Ok(()) };
                }
                let mut tool_catalog = setup::ToolCatalogWatch::new(self, project);
                let mut prepared = setup::prepare_tool_schemas(self, project, None).await?;
                let turn_limit = self.store_call(move |store| store.seat_turn_limit(owner)).await?;
                let mut turn_loop = turn_loop::TurnLoop::new(match turn_limit {
                    Some(SeatTurnLimit::Limited(limit)) => Some(limit),
                    Some(SeatTurnLimit::Unlimited) | None => None,
                });
                let context::RouteContext {
                    mut conversation,
                    raw_projected_transcript,
                    projected_transcript,
                } = context::prepare_route_context(
                    &prompt_context::system_messages(prompt_layers.iter().cloned()),
                    &prior_chat_history,
                    &messages,
                    &transcript_history,
                );
                let mut compaction_hooks = hook_runtime::AutomaticCompactionHooks::default();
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

                // A `/skill` word loads that skill once before the model's first call. The
                // user's message stays exactly as typed.
                let invoked_skill = match messages
                    .iter()
                    .rev()
                    .find(|message| message.role() == Role::User)
                    .map(Message::content)
                {
                    Some(content) if prepared.schemas.iter().any(|tool| tool.name == "skill") => {
                        match crate::message_helpers::typed_text_with_attachments(content) {
                            Some((text, _)) => {
                                self.invoked_skill(project, text).await
                            }
                            None => None,
                        }
                    }
                    _ => None,
                };
                if let Some(name) = invoked_skill {
                    let id = hull_core::ToolCallId::new();
                    let provider_id = hull_core::ProviderCallId::new(format!("call_{}", id.as_uuid().simple()))
                        .map_err(|_| RuntimeError::InvalidToolArguments)?;
                    let call = hull_core::ToolCall::new(id, "skill", serde_json::json!({ "name": name }))
                        .map_err(|_| RuntimeError::InvalidToolArguments)?
                        .with_provider_call_id(provider_id);
                    if tool_turn::run(
                        self,
                        tool_turn::ToolTurnInput {
                            text: String::new(),
                            reasoning: String::new(),
                            tool_calls: vec![call],
                            unrequested_tool_calls: Vec::new(),
                            tool_round: 0,
                            attempt,
                            context: &context,
                            provider_adapter: &provider.adapter,
                            route: &route,
                            request_tool_names: &[],
                            code_tools: &prepared.code_tools,
                            cancellation: &cancellation,
                        },
                        tool_turn::ToolTurnState {
                            compaction_history: &mut compaction_history,
                            current_transcript_ids: &mut current_transcript_ids,
                            conversation: &mut conversation,
                            provider_error: &mut provider_error,
                            awaiting_user_answer: &mut awaiting_user_answer,
                            final_text: &mut final_text,
                            final_reasoning: &mut final_reasoning,
                            yielding_for_reply: &mut yielding_for_reply,
                            delivered_answer: &mut delivered_answer,
                            protected_context: &mut protected_context,
                        },
                    ).await? {
                        return Ok(());
                    }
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
                    // A finished answer goes out as it is. Anything waiting gets the next turn at once.
                    if finishing
                        && task.is_some()
                        && !self.store_call(move |store| store.open_requests(run, owner)).await?.is_empty()
                    {
                        *steering = false;
                        break;
                    }
                    let incoming = match self.store_call(move |store| store.claim_waiting_messages(run, attempt)).await {
                        Ok(incoming) => incoming,
                        Err(error) => {
                            provider_error = Some(error);
                            break;
                        }
                    };
                    claimed_updates.extend(incoming.iter().map(Message::id));
                    let steered = match self.claim_steered_messages(run, (project, owner), &incoming).await {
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
                        let draft = Message::from_text(Role::Assistant, std::mem::take(&mut final_text));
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
                    if tool_catalog.take_changed() {
                        prepared =
                            setup::prepare_tool_schemas(self, project, Some(&prepared)).await?;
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
                    let current_message = |id| {
                        current_transcript_ids.contains(&id)
                            || messages.iter().any(|message| message.id() == id)
                    };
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
                    images = self
                        .load_request_attachments(
                            &*provider.adapter,
                            &route,
                            &mut conversation,
                            &images,
                            KeepAttachments::Turn(&current_message),
                        )
                        .await?;
                    let has_existing_summary = prompt_history
                        .iter()
                        .any(|message| message.covered_up_to().is_some());
                    // A recent provider-reported size far below the limit makes the count request
                    // pure latency; a context-window failure still forces a compaction.
                    if !context_window_retry_pending
                        && last_context_tokens
                            .is_some_and(|tokens| compaction_limits.clearly_fits(tokens))
                    {
                        break 'prepare_compaction;
                    }
                    let size = context_compaction::count_request_input(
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
                    .await?;
                    if !size.counted && !compaction_limits.known && !context_window_retry_pending {
                        // Neither the size nor the limit is known: let the request report its outcome.
                        break 'prepare_compaction;
                    }
                    // What the provider reported for the last response beats an estimate.
                    let prompt_tokens = last_context_tokens
                        .filter(|_| !size.counted)
                        .map_or(size.tokens, |tokens| u32::try_from(tokens).unwrap_or(u32::MAX));
                    let over_limit = compaction_limits.budget(prompt_tokens).needs_compaction;
                    // An estimate cannot show that a refused request now fits.
                    compaction_applied = has_existing_summary
                        && !over_limit
                        && (size.counted || !context_window_retry_pending);
                    if (over_limit || context_window_retry_pending) && !compaction_applied {
                            let (source_prefix, recent) = context_compaction::split_for_compaction(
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
                                    history: prompt_history.to_vec(),
                                    recent_token_target: compaction_limits.recent_target,
                                    max_tokens: compaction_limits.kept_limit(),
                                },
                                cancellation.clone(),
                            )
                            .await?;
                            if source_prefix.is_empty() {
                                if !size.counted {
                                    break 'prepare_compaction;
                                }
                                provider_error = Some(RuntimeError::PromptExceedsBudget {
                                    prompt_tokens,
                                    budget_tokens: compaction_limits.input_limit(),
                                });
                                break 'generation_turns;
                            }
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
                                    older: source_prefix.clone(),
                                    request: messages.clone(),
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

                            let covered_through = context_compaction::covered_through(&source_prefix)
                                .ok_or(RuntimeError::ContextWindowExceeded)?;
                            let summary_message = summary.with_covered_up_to(covered_through);
                            let compacted_history = std::iter::once(summary_message.clone())
                                .chain(recent)
                                .collect::<Vec<_>>();
                            let mut compacted = context_compaction::complete_projection(
                                &protected_context,
                                &compacted_history,
                                &messages,
                                &current_transcript_ids,
                                todo_nudge.as_ref().map(|(nudge, anchor)| (nudge, *anchor)),
                                stop_continuation.as_ref(),
                            );
                            images = self
                                .load_request_attachments(
                                    &*provider.adapter,
                                    &route,
                                    &mut compacted,
                                    &images,
                                    KeepAttachments::Turn(&current_message),
                                )
                                .await?;
                            let compacted_size = context_compaction::count_request_input(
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
                            if compacted_size.counted
                                && compaction_limits.budget(compacted_size.tokens).needs_compaction
                            {
                                provider_error = Some(RuntimeError::PromptExceedsBudget {
                                    prompt_tokens: compacted_size.tokens,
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
                            compaction_history.push(summary_message.clone());
                            conversation = compacted;
                            last_context_tokens = None;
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
                    let mut turn = match model_call::run(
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
                            connection_retries = 0;
                            recovery_started = None;
                            failed_connections.clear();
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
                            {
                                if let Some(delay) = fallback::connection_retry_delay(
                                    provider_failure,
                                    connection_retries,
                                ) {
                                    let started = *recovery_started
                                        .get_or_insert_with(tokio::time::Instant::now);
                                    if started.elapsed().saturating_add(delay) > fallback::MAX_RECOVERY_TIME {
                                        provider_error = Some(error);
                                        break;
                                    }
                                    connection_retries += 1;
                                    self.inner
                                        .tool_activity
                                        .set_retry(run, Some((connection_retries, delay)));
                                    tokio::select! {
                                        () = cancellation.cancelled() => {
                                            provider_error = Some(RuntimeError::Provider(ProviderError::Cancelled));
                                            break;
                                        }
                                        () = tokio::time::sleep(delay) => {
                                            self.inner.tool_activity.set_retry(run, None);
                                            retry_call_kind = Some(call_kind);
                                            final_landing = final_landing_turn;
                                            continue 'generation_turns;
                                        }
                                    }
                                }
                                if (matches!(provider_failure.failure_kind(),
                                            hull_providers::FailureKind::RateLimited
                                                | hull_providers::FailureKind::Transient)
                                        || matches!(provider_failure, ProviderError::MaxTokens { .. }))
                                    && attempt.get() < 3
                                    && recovery_started.is_none_or(|started: tokio::time::Instant| {
                                        started.elapsed() < fallback::MAX_RECOVERY_TIME
                                    })
                                    && let Some((next_route, next_provider, defaults)) =
                                        if matches!(provider_failure, ProviderError::MaxTokens { .. }) {
                                            fallbacks.next()
                                        } else {
                                            failed_connections.insert(fallback::connection(&route));
                                            fallbacks.find(|(candidate, _, _)| {
                                                !failed_connections.contains(&fallback::connection(candidate))
                                            })
                                        }
                                {
                                    recovery_started.get_or_insert_with(tokio::time::Instant::now);
                                    if cancellation.is_cancelled() {
                                        provider_error = Some(RuntimeError::Provider(ProviderError::Cancelled));
                                        break;
                                    }
                                    attempt = fallback::advance(
                                        self, run, &route, &next_route,
                                        crate::provider_error_class::provider_error_class(provider_failure),
                                    ).await?;
                                    route = next_route;
                                    provider = next_provider;
                                    effort = defaults.effort;
                                    max_output_tokens = defaults.max_output_tokens;
                                    // The next provider gets the originals, not copies made for this one.
                                    images.clear();
                                    context_window_retry_used = false;
                                    context_window_retry_pending = false;
                                    context_window_retry_original = None;
                                    retry_call_kind = Some(call_kind);
                                    last_context_tokens = None;
                                    final_landing = final_landing_turn;
                                    continue 'generation_turns;
                                }
                            }
                            // Out of output tokens after tool work: one text-only turn over the
                            // saved results. The cut-off tool call never completed, so it is dropped.
                            if call_kind == turn_loop::CallKind::ToolEnabled
                                && turn_loop.current_tool_round() > 1
                                && !cancellation.is_cancelled()
                                && matches!(&error, RuntimeError::Provider(ProviderError::MaxTokens { .. }))
                            {
                                let note = Message::from_text(Role::System, "Your last response stopped at the output limit, and no tool call in it ran. Tools are now unavailable. Using the tool results above, reply briefly: give the answer if the evidence supports it, otherwise say what finished and what is still missing.");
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
                    };
                    // A blank close after a final send uses the text that actually reached the recipient.
                    if let Some(answer) = delivered_answer.take()
                        && turn.tool_calls.is_empty() && turn.text.trim().is_empty()
                    {
                        turn.text = answer;
                    }
                    // A blank close that would fail the work gets one chance to answer whoever is waiting.
                    if call_kind == turn_loop::CallKind::ToolEnabled
                        && turn.tool_calls.is_empty() && turn.text.trim().is_empty()
                        && !answer_requested
                        && !cancellation.is_cancelled()
                        && turn_loop.can_reserve_continuation_round()
                        && let (Some(project), Some(task)) = (project, task)
                        && let Some(request) = generation_finalization::missing_answer(
                            self, project, task, run, attempt, owner,
                        ).await?
                    {
                        answer_requested = true;
                        let note = Message::from_text(Role::System, request);
                        self.persist_transcript(run, attempt, note.clone()).await?;
                        current_transcript_ids.insert(note.id());
                        compaction_history.push(note);
                        turn_loop.record_tool_round();
                        continue 'generation_turns;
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
                    let crate::provider_stream::ProviderTurn {
                        text,
                        reasoning,
                        tool_calls,
                        unrequested_tool_calls,
                        ..
                    } = turn;
                    let should_stop_generation = tool_turn::run(
                        self,
                        tool_turn::ToolTurnInput {
                            text,
                            reasoning,
                            tool_calls,
                            unrequested_tool_calls,
                            tool_round: turn_loop.current_tool_round(),
                            attempt,
                            context: &context,
                            provider_adapter: &provider.adapter,
                            route: &route,
                            request_tool_names: &request_tool_names,
                            code_tools: &prepared.code_tools,
                            cancellation: &cancellation,
                        },
                        tool_turn::ToolTurnState {
                            compaction_history: &mut compaction_history,
                            current_transcript_ids: &mut current_transcript_ids,
                            conversation: &mut conversation,
                            provider_error: &mut provider_error,
                            awaiting_user_answer: &mut awaiting_user_answer,
                            final_text: &mut final_text,
                            final_reasoning: &mut final_reasoning,
                            yielding_for_reply: &mut yielding_for_reply,
                            delivered_answer: &mut delivered_answer,
                            protected_context: &mut protected_context,
                        },
                    )
                    .await?;
                    if should_stop_generation {
                        break 'generation_turns;
                    }
                    turn_loop.record_tool_round();
                }
                Ok(())
            }.await;
            if let Err(error) = generation_result {
                provider_error = Some(error);
            }
            if matches!(
                provider_error,
                Some(
                    RuntimeError::ContextWindowExceeded
                        | RuntimeError::PromptExceedsBudget { .. }
                        | RuntimeError::Provider(ProviderError::ContextWindowExceeded)
                )
            ) && prompt_layers
                .iter()
                .any(|layer| layer.source.is_some() && !layer.content.is_empty())
            {
                let limits = context_compaction::CompactionLimits::new(
                    self.route_model_limits(&route).await,
                    max_output_tokens,
                );
                let count = context_compaction::CountRequest {
                    adapter: provider.adapter.clone(),
                    route: route.clone(),
                    messages: Vec::new(),
                    tools: Default::default(),
                    max_output_tokens,
                    effort: effort.clone(),
                    images: Vec::new(),
                };
                if let Some(error) = prompt_context::instruction_budget_error(
                    prompt_layers,
                    count,
                    limits.input_limit(),
                    cancellation.clone(),
                )
                .await
                {
                    provider_error = Some(error);
                }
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
                let message = Message::from_text(Role::Assistant, final_text.clone())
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
                match generation_finalization::work_completion(
                    self, project, task, run, attempt, owner,
                )
                .await
                {
                    // An explicit completion leaves nothing to complete, and a reply that came back
                    // needs no acknowledgement, so a blank final answer only fails work the run
                    // never finished.
                    Ok(hull_store::RunWorkCompletion::AnswerNeeded(_))
                        if final_text.trim().is_empty() =>
                    {
                        completed = false;
                        finalization_error.get_or_insert(RuntimeError::EmptyResponse);
                    }
                    Ok(
                        hull_store::RunWorkCompletion::AnswerNeeded(_)
                        | hull_store::RunWorkCompletion::Ready(_),
                    ) => match self
                        .write_work_evidence_artifact(project, run, &message)
                        .await
                    {
                        Ok(evidence) => source_work_evidence = Some((task, evidence)),
                        Err(error) => {
                            completed = false;
                            finalization_error.get_or_insert(error);
                        }
                    },
                    Ok(hull_store::RunWorkCompletion::NotNeeded) => {}
                    Err(error) => {
                        completed = false;
                        finalization_error.get_or_insert(error);
                    }
                }
            }

            // A cancellation may arrive while the last assistant message or evidence is saved.
            let was_cancelled = was_cancelled || cancellation.is_cancelled();
            let mut terminal_state = None;
            let mut joined_tasks = Vec::new();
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
                    match self.store_call(move |store| store.joined_tasks(run)).await {
                        Ok(tasks) => joined_tasks = tasks,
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
            if !claimed_updates.is_empty() {
                // Only a finished answer uses up what it read. Stop-seat deletes the rest, so
                // requeue surviving messages as their own tasks. Never restart the interrupted run.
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
                && !joined_tasks.is_empty()
            {
                // Answered together, so a sender with several requests here hears back once.
                let own = task.filter(|_| answers_own_task);
                self.send_final_answer(crate::tools::messaging::FinalAnswer {
                    run,
                    project,
                    tasks: own.into_iter().chain(joined_tasks).collect(),
                    seat: owner,
                })
                .await;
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
