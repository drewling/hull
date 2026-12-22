use super::{
    ContentBlock, Message, MessageId, NativeSearchContext, ProviderError, Role, RunState, Runtime,
    RuntimeError, ToolOutcome, ToolResult, context_compaction, generation_activation,
    generation_finalization, generation_payload, hook_runtime, hooks, prompt_context,
};
use crate::{provider_usage::ResponseSource, request_images::KeepAttachments};

mod context;
mod model_call;
mod response;
mod retry;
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
        let started = std::time::Instant::now();
        tracing::info!(name: "hull.timing.local_setup_started", stage = "local_setup", "turn preparation started");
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
            let (project, seat) = match activation.scope {
                Some(scope) => (Some(scope.project()), activation.context.owner),
                None => (None, hull_core::SeatId::HULL_LEAD),
            };
            activation.prior_chat_history =
                self.load_generation_chat_history(project, seat).await?;
            prompt_layers =
                prompt_context::prepare_generation_instructions(self, &mut activation).await?;
            setup::prepare(self, &mut activation).await
        }
        .await;
        tracing::info!(name: "hull.timing.local_setup_finished",
            stage = "local_setup",
            elapsed_ms = started.elapsed().as_millis(),
            success = prompt.is_ok(),
            "turn preparation finished"
        );
        let generation_activation::GenerationActivation {
            attempt,
            scope,
            messages,
            max_output_tokens,
            effort,
            route,
            provider,
            context,
            transcript_history,
            mut prior_chat_history,
            default_system_message,
            cancellation,
        } = activation;

        let run = context.run;
        let owner = context.owner;
        let task = context.task();
        {
            let project = context.project();
            let mut final_text = String::new();
            let mut final_reasoning = String::new();
            let mut yielding_for_reply = false;
            let mut claimed_updates = false;
            let mut provider_error = None;
            let mut context_recovery: Option<model_call::ContextRecovery> = None;
            let mut recovery = retry::RouteRecovery::default();
            let mut final_landing = false;
            let mut previous_input = None;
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
                // Subscribe first, so a tool change during preparation still reaches the next round.
                let mut tool_catalog = setup::ToolCatalogWatch::new(self, project);
                let mut prepared = setup::prepare_tool_schemas(self, project, None).await?;
                // A saved full-context report belongs to this selected route and model.  It avoids a
                // serial provider count for a fresh turn that is safely far from compaction.
                let mut last_context_tokens = match self.restore_context_usage(project, owner).await? {
                    Some((_, crate::ContextUsageState::Reported(reading)))
                        if reading.route == route.id && reading.model == route.model =>
                    {
                        reading.tokens.context_total
                    }
                    _ => None,
                };
                let mut reported_request = self
                    .inner
                    .reported_requests
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?
                    .get(&owner)
                    .filter(|reported| reported.context_total == last_context_tokens)
                    .cloned()
                    .unwrap_or_default();
                let mut tool_round: u64 = 1;
                let mut prompt_messages = prompt_context::system_messages(prompt_layers.iter().cloned());
                prompt_messages.insert(0, default_system_message.clone());
                let mut images = self.load_history_attachments(&mut prior_chat_history).await?;
                let context::RouteContext {
                    protected: mut protected_context,
                    history: mut compaction_history,
                    mut current_transcript_ids,
                    mut last_anchor,
                } = context::prepare_route_context(
                    &prompt_messages,
                    &prior_chat_history,
                    &messages,
                    &transcript_history,
                );
                let mut compaction_hooks = hook_runtime::AutomaticCompactionHooks::default();
                drop((transcript_history, prior_chat_history, prompt_messages));
                let mut todo_nudge = None;
                let mut plan_watch = crate::todo::PlanWatch::new(self, project, owner);

                // A `/skill` word loads that skill once before the model's first call. The
                // user's message stays exactly as typed.
                let skill_call = match messages
                    .iter()
                    .rev()
                    .find(|message| message.role() == Role::User)
                    .map(Message::content)
                {
                    Some(content) if prepared.schemas.iter().any(|tool| tool.name == "skill") => {
                        match crate::message_helpers::typed_text_with_attachments(content) {
                            Some((text, _)) => {
                                self.invoked_skill(project, text).await.and_then(skill_load_call)
                            }
                            None => None,
                        }
                    }
                    _ => None,
                };
                let completed_auto_skill = skill_call.is_some();
                if let Some(call) = skill_call
                    && tool_turn::run(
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
                            request_tools: &[],
                            available_tool_names: &prepared.available_tool_names,
                            cancellation: &cancellation,
                        },
                        tool_turn::ToolTurnState {
                            compaction_history: &mut compaction_history,
                            current_transcript_ids: &mut current_transcript_ids,
                            last_anchor: &mut last_anchor,
                            provider_error: &mut provider_error,
                            awaiting_user_answer: &mut awaiting_user_answer,
                            final_text: &mut final_text,
                            final_reasoning: &mut final_reasoning,
                            yielding_for_reply: &mut yielding_for_reply,
                            protected_context: &mut protected_context,
                        },
                    ).await?
                {
                    return Ok(());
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
                    let answers_requests = finishing
                        && task.is_some()
                        && !self.store_call(move |store| store.open_requests(run, owner)).await?.is_empty();
                    let incoming = match self.store_call(move |store| store.claim_waiting_messages(run, attempt)).await {
                        Ok(incoming) => incoming,
                        Err(error) => {
                            provider_error = Some(error);
                            break;
                        }
                    };
                    // A finished answer goes out as it is unless something for this work supersedes
                    // it. Anything else waiting gets the next turn at once.
                    if answers_requests && incoming.is_empty() {
                        *steering = false;
                        break;
                    }
                    claimed_updates |= !incoming.is_empty();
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
                        finishing = false;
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
                    // The reminder is optional context: read the plan once, then again only after a
                    // save; a failed read drops the reminder rather than ending unrelated work.
                    if !final_landing_turn
                        && !cancellation.is_cancelled()
                        && plan_watch.take_stale()
                    {
                        match self.unfinished_todo_nudge(run, attempt, owner).await {
                            Ok(nudge) if !cancellation.is_cancelled() => {
                                let anchor = todo_nudge.take().map(|(_, anchor)| anchor).or(last_anchor);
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
                    let call_tools = if final_landing_turn {
                        std::sync::Arc::default()
                    } else {
                        prepared.schemas.clone()
                    };
                    let mut compaction_applied = false;
                    let context_window_retry_pending = context_recovery.as_ref().is_some_and(|recovery| !recovery.compacted);
                    let mut outbound_request;
                    let mut estimated_input = None;
                    let projected_request;
                    // Counting and dispatch share these validated bytes; later rounds reuse what an
                    // earlier round already read and re-read only newly added attachments.
                    'prepare_compaction: {
                    let current_message = |id| {
                        current_transcript_ids.contains(&id)
                            || messages.iter().any(|message| message.id() == id)
                    };
                    let compaction_limits = self.compaction_limits(&route, &*provider.adapter, max_output_tokens).await;
                    let max_output_tokens = compaction_limits.request_output;
                    let target = compaction_limits.compaction_target(self.auto_compact_percent());
                    let prompt_history = context_compaction::covered_summary_projection(&compaction_history);
                    let full_projection = context_compaction::complete_projection(
                        &protected_context,
                        &prompt_history,
                        &messages,
                        &current_transcript_ids,
                        (!final_landing_turn)
                            .then(|| todo_nudge.as_ref().map(|(nudge, anchor)| (nudge, *anchor)))
                            .flatten(),
                        stop_continuation.as_ref(),
                    );
                    last_anchor = full_projection.last().map(hull_core::Message::id);
                    let new_input_upper_bound = context_compaction::new_input_upper_bound(
                        &full_projection, &call_tools, &reported_request,
                    );
                    projected_request = context_compaction::ReportedRequest {
                        messages: full_projection.iter().map(Message::id).collect(),
                        tools: call_tools.clone(),
                        context_total: None,
                    };
                    let mut outbound_messages = crate::provider_dispatch::prepare_dispatch(
                        self, full_projection, true,
                    ).await?;
                    if provider.adapter.system_instructions_too_long(&outbound_messages)
                        && let Some(error) =
                            prompt_context::system_instruction_limit_error(&prompt_layers)
                    {
                        provider_error = Some(error);
                        break 'generation_turns;
                    }
                    images = self
                        .load_request_attachments(
                            &*provider.adapter,
                            &route,
                            &mut outbound_messages,
                            &images,
                            KeepAttachments::Turn(&current_message),
                        )
                        .await?;
                    let count = context_compaction::CountRequest {
                        adapter: provider.adapter.clone(),
                        route: route.clone(),
                        messages: outbound_messages,
                        tools: call_tools.clone(),
                        max_output_tokens,
                        effort: effort.clone(),
                        images: images.clone(),
                    };
                    // A recent provider-reported size far below the limit makes the count request
                    // pure latency; a context-window failure still forces a compaction.
                    let (count_adapter, request, estimate) =
                        context_compaction::prepare_outbound_request(
                            count,
                            Some(owner.to_string()),
                        );
                    if !context_window_retry_pending
                        && (last_context_tokens.is_some() || images.is_empty())
                        && context_compaction::has_ample_room(
                            last_context_tokens,
                            estimate,
                            request.messages().len(),
                            new_input_upper_bound,
                            target,
                        )
                    {
                        outbound_request = request;
                        // Keep the baseline for the first round that needs a count.
                        estimated_input = Some(estimate);
                        break 'prepare_compaction;
                    }
                    let (size, request) = context_compaction::count_prepared_outbound_request(
                        count_adapter,
                        request,
                        estimate,
                        cancellation.clone(),
                    )
                    .await?;
                    outbound_request = request;
                    if !size.counted && !compaction_limits.known && !context_window_retry_pending {
                        // Neither the size nor the limit is known: let the request report its outcome.
                        break 'prepare_compaction;
                    }
                    estimated_input = (!size.counted).then_some(size.tokens);
                    let prompt_tokens = size.prompt_tokens(previous_input);
                    let over_limit = prompt_tokens >= target;
                    if (over_limit || context_window_retry_pending) && !compaction_applied {
                            tracing::info!(
                                trigger = if context_window_retry_pending { "provider_rejection" } else if size.counted { "count" } else { "estimate" },
                                window = compaction_limits.context_window,
                                target, prompt_tokens, last_context_tokens,
                                content_bytes = ?model_call::context_sizes(outbound_request.messages()).ok(),
                                "starting automatic compaction"
                            );
                            let _compaction = self.begin_compaction(project, owner, run, crate::manual_compaction::CompactionEntry::Automatic)?;
                            let fixed_context = context_compaction::complete_projection(
                                &protected_context, &[], &messages, &current_transcript_ids,
                                (!final_landing_turn).then(|| todo_nudge.as_ref().map(|(nudge, anchor)| (nudge, *anchor))).flatten(),
                                stop_continuation.as_ref(),
                            );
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
                                    protected_context: fixed_context,
                                    history: prompt_history.to_vec(),
                                    recent_token_target: compaction_limits.recent_target,
                                    max_tokens: target.saturating_sub(compaction_limits.summary_output),
                                    force_prefix: true,
                                },
                                cancellation.clone(),
                            )
                            .await?;
                            if source_prefix.is_empty() {
                                if !size.counted || context_window_retry_pending || !compaction_limits.budget(prompt_tokens).needs_compaction {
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
                            let compacted = context_compaction::complete_projection(
                                &protected_context,
                                &compacted_history,
                                &messages,
                                &current_transcript_ids,
                                (!final_landing_turn)
                                    .then(|| todo_nudge.as_ref().map(|(nudge, anchor)| (nudge, *anchor)))
                                    .flatten(),
                                stop_continuation.as_ref(),
                            );
                            let compacted_anchor = compacted.last().map(hull_core::Message::id);
                            let mut outbound_messages = crate::provider_dispatch::prepare_dispatch(
                                self, compacted, true,
                            ).await?;
                            images = self
                                .load_request_attachments(
                                    &*provider.adapter,
                                    &route,
                                    &mut outbound_messages,
                                    &images,
                                    KeepAttachments::Turn(&current_message),
                                )
                                .await?;
                            let (compacted_size, request) = context_compaction::count_outbound_request(
                                context_compaction::CountRequest {
                                    adapter: provider.adapter.clone(),
                                    route: route.clone(),
                                    messages: outbound_messages,
                                    tools: call_tools.clone(),
                                    max_output_tokens,
                                    effort: effort.clone(),
                                    images: images.clone(),
                                },
                                Some(owner.to_string()),
                                cancellation.clone(),
                            )
                            .await?;
                            if compacted_size.counted
                                && compaction_limits.budget(compacted_size.tokens).needs_compaction
                            {
                                provider_error = Some(context_recovery.take().map_or(
                                    RuntimeError::PromptExceedsBudget {
                                        prompt_tokens: compacted_size.tokens,
                                        budget_tokens: compaction_limits.input_limit(),
                                    },
                                    |recovery| recovery.error,
                                ));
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
                            // The compacted request's first event then clears the live meter.
                            self.invalidate_context_usage(owner);
                            compaction_history.push(summary_message.clone());
                            last_anchor = compacted_anchor;
                            estimated_input = (!compacted_size.counted).then_some(compacted_size.tokens);
                            outbound_request = request;
                            last_context_tokens = None;
                            compaction_applied = true;
                    }
                    }
                    if context_window_retry_pending {
                        if compaction_applied {
                            if let Some(recovery) = &mut context_recovery {
                                recovery.compacted = true;
                            }
                        } else {
                            provider_error = context_recovery.take().map(|recovery| recovery.error);
                            break 'generation_turns;
                        }
                    }
                    let turn = match model_call::run(
                        self,
                        model_call::ProviderCallInput {
                            context: &context,
                            attempt,
                            adapter: &provider.adapter,
                            request: outbound_request,
                            layers: &prompt_layers,
                            cancellation: &cancellation,
                            usage_source,
                        },
                        model_call::ProviderCallState {
                            final_text: &mut final_text,
                            final_reasoning: &mut final_reasoning,
                            context_recovery: &mut context_recovery,
                        },
                    )
                    .await
                    {
                        model_call::ProviderCallOutcome::Turn(turn) => {
                            recovery.reset();
                            context_recovery = None;
                            previous_input = None;
                            if let Some(usage) = &turn.tokens {
                                let input = usage.input + usage.cache_read.unwrap_or(0) + usage.cache_write.unwrap_or(0);
                                last_context_tokens = usage.context_total.map(|_| input + usage.output);
                                reported_request = context_compaction::ReportedRequest {
                                    context_total: usage.context_total,
                                    ..projected_request
                                };
                                self.inner
                                    .reported_requests
                                    .lock()
                                    .map_err(|_| RuntimeError::StoreWorkerFailed)?
                                    .insert(owner, reported_request.clone());
                                previous_input = estimated_input.zip(u32::try_from(input).ok());
                            }
                            turn
                        }
                        model_call::ProviderCallOutcome::Retry => {
                            final_landing = final_landing_turn;
                            continue 'generation_turns;
                        }
                        model_call::ProviderCallOutcome::Failed { error, activity_started } => {
                            if !cancellation.is_cancelled()
                                && let RuntimeError::Provider(provider_failure) = &error
                            {
                                match recovery.next(provider_failure, activity_started) {
                                    retry::Recovery::Wait { retry, delay } => {
                                        self.inner.tool_activity.set_provider_status(
                                            run,
                                            Some(format!("Retry {retry} after {}s", delay.as_secs())),
                                        );
                                        tokio::select! {
                                            () = cancellation.cancelled() => {
                                                provider_error = Some(RuntimeError::Provider(ProviderError::Cancelled));
                                                break;
                                            }
                                            () = tokio::time::sleep(delay) => {
                                                self.inner.tool_activity.set_provider_status(run, None);
                                                final_landing = final_landing_turn;
                                                continue 'generation_turns;
                                            }
                                        }
                                    }
                                    retry::Recovery::Fail => {}
                                }
                            }
                            // Out of output tokens after tool work: one text-only turn over the
                            // saved results. The cut-off tool call never completed, so it is dropped.
                            if !final_landing_turn
                                && (completed_auto_skill || tool_round > 1)
                                && !cancellation.is_cancelled()
                                && matches!(&error, RuntimeError::Provider(ProviderError::MaxTokens { .. }))
                            {
                                let note = Message::from_text(Role::System, "Your last response stopped at the output limit, and no tool call in it ran. Tools are now unavailable. Using the tool results above, reply briefly: give the answer if the evidence supports it, otherwise say what finished and what is still missing.");
                                self.persist_transcript(run, attempt, note.clone()).await?;
                                current_transcript_ids.insert(note.id());
                                compaction_history.push(note);
                                final_landing = true;
                                continue 'generation_turns;
                            }
                            provider_error = Some(error);
                            break;
                        }
                    };
                    // A blank close that would fail the work gets one chance to answer whoever is waiting.
                    if !final_landing_turn
                        && turn.tool_calls.is_empty() && turn.text.trim().is_empty()
                        && !answer_requested
                        && !cancellation.is_cancelled()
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
                        continue 'generation_turns;
                    }
                    if final_landing_turn || turn.tool_calls.is_empty() {
                        match response::run(
                            self,
                            response::ProviderResponseInput {
                                turn,
                                final_landing_turn,
                                attempt,
                                last_anchor,
                                context: &context,
                                cancellation: &cancellation,
                            },
                            response::ProviderResponseState {
                                final_text: &mut final_text,
                                final_reasoning: &mut final_reasoning,
                                provider_error: &mut provider_error,
                                stop_continuation: &mut stop_continuation,
                            },
                        )
                        .await?
                        {
                            response::ProviderResponseAction::Continue => {
                                continue 'generation_turns;
                            }
                            response::ProviderResponseAction::Stop => {
                                if final_landing_turn {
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
                            tool_round,
                            attempt,
                            context: &context,
                            provider_adapter: &provider.adapter,
                            route: &route,
                            request_tools: &call_tools,
                            available_tool_names: &prepared.available_tool_names,
                            cancellation: &cancellation,
                        },
                        tool_turn::ToolTurnState {
                            compaction_history: &mut compaction_history,
                            current_transcript_ids: &mut current_transcript_ids,
                            last_anchor: &mut last_anchor,
                            provider_error: &mut provider_error,
                            awaiting_user_answer: &mut awaiting_user_answer,
                            final_text: &mut final_text,
                            final_reasoning: &mut final_reasoning,
                            yielding_for_reply: &mut yielding_for_reply,
                            protected_context: &mut protected_context,
                        },
                    )
                    .await?;
                    if should_stop_generation {
                        break 'generation_turns;
                    }
                    tool_round = tool_round.saturating_add(1);
                }
                Ok(())
            }.await;
            if let Err(error) = generation_result {
                provider_error = Some(error);
            }
            if provider_error
                .as_ref()
                .is_some_and(RuntimeError::is_context_limit)
                && prompt_layers
                    .iter()
                    .any(|layer| layer.source.is_some() && !layer.content.is_empty())
            {
                let limits = self
                    .compaction_limits(&route, &*provider.adapter, max_output_tokens)
                    .await;
                let max_output_tokens = limits.request_output;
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
            let prompt_blocked = matches!(provider_error, Some(RuntimeError::PromptBlocked(_)));
            let mut outcome = if cancellation.is_cancelled()
                || matches!(
                    provider_error,
                    Some(RuntimeError::Provider(ProviderError::Cancelled))
                ) {
                generation_finalization::Outcome::Cancelled
            } else if let Some(error) = provider_error {
                generation_finalization::Outcome::Failed(error)
            } else if yielding_for_reply {
                generation_finalization::Outcome::WaitingForReply
            } else if awaiting_user_answer {
                generation_finalization::Outcome::WaitingForUser
            } else {
                generation_finalization::Outcome::Completed
            };
            let mut final_assistant_message = None;
            let mut source_work_evidence = None;
            // A failed run publishes no partial answer, except the notice for a blocked prompt.
            if matches!(
                outcome,
                generation_finalization::Outcome::Completed
                    | generation_finalization::Outcome::WaitingForUser
            ) || (!final_text.is_empty()
                && (matches!(outcome, generation_finalization::Outcome::Cancelled)
                    || prompt_blocked))
            {
                let message = Message::from_text(Role::Assistant, final_text.clone())
                    .with_reasoning_summary(&final_reasoning);
                match self.persist_transcript(run, attempt, message.clone()).await {
                    Ok(()) => final_assistant_message = Some(message),
                    Err(error) => outcome = generation_finalization::Outcome::Failed(error),
                }
            }
            if matches!(outcome, generation_finalization::Outcome::Completed)
                && !cancellation.is_cancelled()
                && let Some(message) = final_assistant_message
                && let (Some(project), Some(task)) = (project, task)
            {
                match self
                    .store_call(move |store| {
                        store.run_work_completion(project, task, run, attempt, owner)
                    })
                    .await
                {
                    Ok(hull_store::RunWorkCompletion::AnswerNeeded)
                        if final_text.trim().is_empty() =>
                    {
                        outcome =
                            generation_finalization::Outcome::Failed(RuntimeError::EmptyResponse);
                    }
                    Ok(
                        hull_store::RunWorkCompletion::AnswerNeeded
                        | hull_store::RunWorkCompletion::Ready,
                    ) => {
                        match self
                            .write_work_evidence_artifact(project, run, &message)
                            .await
                        {
                            Ok(evidence) => {
                                let path_context =
                                    self.message_path_context(Some(project), owner).await;
                                source_work_evidence = Some((
                                    task,
                                    evidence,
                                    final_text.clone(),
                                    attempt,
                                    path_context,
                                ));
                            }
                            Err(error) => outcome = generation_finalization::Outcome::Failed(error),
                        }
                    }
                    Ok(hull_store::RunWorkCompletion::NotNeeded) => {}
                    Err(error) => outcome = generation_finalization::Outcome::Failed(error),
                }
            }

            // Stop wins after a successful save; a failed save must remain visible and retryable.
            if cancellation.is_cancelled()
                && !matches!(outcome, generation_finalization::Outcome::Failed(_))
            {
                outcome = generation_finalization::Outcome::Cancelled;
            }
            let mut joined_tasks = Vec::new();
            if outcome.state() == RunState::Completed && claimed_updates {
                match self.store_call(move |store| store.joined_tasks(run)).await {
                    Ok(tasks) => joined_tasks = tasks,
                    Err(error) => outcome = generation_finalization::Outcome::Failed(error),
                }
            }
            if cancellation.is_cancelled()
                && !matches!(outcome, generation_finalization::Outcome::Failed(_))
            {
                outcome = generation_finalization::Outcome::Cancelled;
            }
            let mut terminal_state = Some(outcome.state());
            let completes_work =
                source_work_evidence.is_some() && outcome.state() == RunState::Completed;
            let persisted = generation_finalization::persist_terminal_state(
                self,
                &context,
                outcome.state(),
                outcome.failure_detail(),
                source_work_evidence,
            )
            .await;
            let persisted = match persisted {
                Err(error) if completes_work => {
                    // Nothing was written, so end the run as failed rather than leave it running.
                    outcome = generation_finalization::Outcome::Failed(error);
                    terminal_state = Some(RunState::Failed);
                    generation_finalization::persist_terminal_state(
                        self,
                        &context,
                        outcome.state(),
                        outcome.failure_detail(),
                        None,
                    )
                    .await
                }
                other => other,
            };
            match persisted {
                Ok(released_messages) => {
                    for message in released_messages {
                        self.spawn_delivery(message);
                    }
                }
                Err(error) => {
                    terminal_state = None;
                    outcome = generation_finalization::Outcome::Failed(error);
                }
            }
            *terminal = terminal_state;
            if terminal_state == Some(RunState::Completed)
                && let Some(project) = project
                && !joined_tasks.is_empty()
            {
                let own = task.filter(|_| answers_own_task);
                self.send_final_answer(crate::tools::messaging::FinalAnswer {
                    run,
                    project,
                    tasks: own.into_iter().chain(joined_tasks).collect(),
                    seat: owner,
                })
                .await;
            }
            outcome.into_result()
        }
    }
}

/// The `skill` call that loads a skill the user named before the model's first call.
fn skill_load_call(name: String) -> Option<hull_core::ToolCall> {
    let id = hull_core::ToolCallId::new();
    let provider_id =
        hull_core::ProviderCallId::new(format!("call_{}", id.as_uuid().simple())).ok()?;
    Some(
        hull_core::ToolCall::new(id, "skill", serde_json::json!({ "name": name }))
            .ok()?
            .with_provider_call_id(provider_id),
    )
}
