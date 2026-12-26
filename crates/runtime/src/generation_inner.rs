use super::{
    ContentBlock, Message, MessageId, NativeSearchContext, ProviderError, Role, RunState, Runtime,
    RuntimeError, ToolOutcome, ToolResult, context_compaction, generation_activation,
    generation_finalization, generation_payload, hook_runtime, hooks, prompt_context,
};
use crate::{provider_usage::ResponseSource, request_images::KeepAttachments};

pub(crate) mod compaction;
mod context;
mod model_call;
mod response;
mod retry;
mod setup;
mod tool_turn;

const OUTPUT_LIMIT: &str = "Your last response stopped at the output limit, and no tool call in it ran. Tools are now unavailable. Using the tool results above, reply briefly: give the answer if the evidence supports it, otherwise say what finished and what is still missing.";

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
        let mut age_note = None;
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
            // A cleared or fresh chat has no old history to date.
            if !activation.prior_chat_history.is_empty() {
                age_note = self
                    .store_call(move |store| store.last_turn_ended_at(project, seat))
                    .await?
                    .and_then(|last| {
                        context::age_note(
                            last,
                            hull_core::Timestamp::now(),
                            &jiff::tz::TimeZone::system(),
                        )
                    });
            }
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
            let mut joined = false;
            let mut triaged = false;
            let mut provider_error = None;
            let mut context_recovery: Option<model_call::ContextRecovery> = None;
            let mut recovery = retry::RouteRecovery::default();
            let mut final_landing = false;
            let mut stop_continuation: Option<(MessageId, Vec<Message>)> = None;
            let mut awaiting_user_answer = false;
            let mut answer_requested = false;
            let follow_up = messages.iter().any(crate::is_side_reply_follow_up);
            let mut owes_nothing = false;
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
                // The last reported size, kept across restarts, for this selected route and model.
                let mut last_context_tokens = match self.restore_context_usage(project, owner).await? {
                    Some((_, crate::ContextUsageState::Reported(reading)))
                        if reading.route == route.id && reading.model == route.model =>
                    {
                        // The reply it came with is part of the next request too.
                        reading.tokens.context_total.map(|input| input + reading.tokens.output)
                    }
                    _ => None,
                };
                // A restored reading has no matching schema snapshot, so it conservatively adds
                // the current full schema. A reading made during this run records its schema below.
                let mut last_context_tool_tokens = None;
                let mut tool_round: u64 = 1;
                let mut prompt_messages = prompt_context::system_messages(prompt_layers.iter().cloned());
                prompt_messages.insert(0, default_system_message.clone());
                self.leave_out_missing_attachments(&mut prior_chat_history).await?;
                let mut sent = Vec::new();
                let mut images;
                let context::RouteContext {
                    protected: mut protected_context,
                    history: mut compaction_history,
                    mut current_transcript_ids,
                    mut last_anchor,
                    unsaved,
                } = context::prepare_route_context(
                    &prompt_messages,
                    &prior_chat_history,
                    &messages,
                    &transcript_history,
                    age_note,
                );
                let mut compaction_hooks = hook_runtime::AutomaticCompactionHooks::default();
                drop((transcript_history, prior_chat_history, prompt_messages));
                let mut plan_reminders = crate::todo::PlanReminders::new(self, project, owner);
                // A new message must not send the seat back to read a result that will arrive.
                for command in self.inner.shell_tasks.waking_commands_before(owner, run) {
                    plan_reminders.add(crate::project_shell::still_running_reminder(&command));
                }
                let summary_seat = (project, owner);
                // Kept in model history but never saved, so no summary may end on one.
                let mut unsaved: std::collections::HashSet<_> = unsaved.into_iter().collect();
                // Cleared by each summary until the context is small again, so one that frees
                // too little is not redone at every step.
                let mut summarize_early = true;

                // Each `/skill` word loads that skill once before the model's first call. The
                // user's message stays exactly as typed.
                let skill_calls = match messages
                    .iter()
                    .rev()
                    .find(|message| message.role() == Role::User)
                    .map(Message::content)
                {
                    Some(content) if prepared.schemas.iter().any(|tool| tool.name == "skill") => {
                        match crate::message_helpers::typed_text_with_attachments(content) {
                            Some((text, _)) => self
                                .invoked_skills(project, text)
                                .await
                                .into_iter()
                                .filter_map(|name| skill_load_call(name, text))
                                .collect(),
                            None => Vec::new(),
                        }
                    }
                    _ => Vec::new(),
                };
                let completed_auto_skill = !skill_calls.is_empty();
                if completed_auto_skill
                    && tool_turn::run(
                        self,
                        tool_turn::ToolTurnInput {
                            text: String::new(),
                            reasoning: String::new(),
                            tool_calls: skill_calls,
                            unrequested_tool_calls: Vec::new(),
                            tool_round: 0,
                            attempt,
                            context: &context,
                            provider_adapter: &provider.adapter,
                            route: &route,
                            request_tools: &[],
                            available_tool_names: &prepared.available_tool_names,
                            cancellation: &cancellation,
                            sole_request: None,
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
                            triaged: &mut triaged,
                            protected_context: &mut protected_context,
                        },
                    ).await?
                {
                    return Ok(());
                }
                'generation_turns: loop {
                    if cancellation.is_cancelled() {
                        break;
                    }
                    self.side_reply_settled(summary_seat, &cancellation).await;
                    // Saving an urgent interruption and claiming ordinary delivery share this
                    // boundary. Once held, no late interruption can be claimed behind a call.
                    let steering = active_run.steering_gate.lock().await;
                    if cancellation.is_cancelled() {
                        break;
                    }
                    let claim = move |store: hull_store::Store| {
                        let mut incoming = store.claim_waiting_messages(run, attempt)?;
                        let message = crate::wake_runtime::command_result_message;
                        incoming.extend(store.claim_command_results(run, attempt, message)?);
                        Ok(incoming)
                    };
                    let incoming = match self.store_call(claim).await {
                        Ok(incoming) => incoming,
                        Err(error) => {
                            provider_error = Some(error);
                            break;
                        }
                    };
                    claimed_updates |= !incoming.is_empty();
                    let steered = match self.claim_steered_messages(run, (project, owner), &incoming).await {
                        Ok(steered) => steered,
                        Err(error) => {
                            provider_error = Some(error);
                            break;
                        }
                    };
                    let answered_beside = self.take_side_replies(summary_seat, &compaction_history);
                    drop(steering);
                    joined |= !(incoming.is_empty() && steered.is_empty() && answered_beside.is_empty());
                    // Its last message is the reminder, which is for this turn only.
                    unsaved.extend(answered_beside.last().map(Message::id));
                    for message in answered_beside.into_iter().chain(steered).chain(incoming) {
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
                    if tool_catalog.take_changed() {
                        prepared =
                            setup::prepare_tool_schemas(self, project, Some(&prepared)).await?;
                    }
                    let call_tools = if final_landing_turn {
                        std::sync::Arc::default()
                    } else {
                        prepared.schemas.clone()
                    };
                    let mut swapped = false;
                    if let Some(pending) = self.take_pending_summary(summary_seat, &compaction_history, true) {
                        match pending.wait(&cancellation).await {
                            Ok(Some(summary)) => {
                                swapped = self.save_summary(run, attempt, owner, summary, &mut compaction_history).await?;
                            }
                            Ok(None) => {}
                            Err(error) => {
                                summarize_early = false;
                                tracing::warn!(%error, "early compaction summary failed; compacting when the context fills");
                            }
                        }
                        if swapped {
                            last_context_tokens = None;
                            plan_reminders.chat_summarized();
                        }
                    }
                    let context_window_retry_pending = context_recovery.as_ref().is_some_and(|recovery| !recovery.compacted);
                    let mut outbound_request;
                    let mut context_tokens;
                    // This step waited for a summary of its own history, so it will not get smaller.
                    let mut summarized = false;
                    let compaction_limits = self.compaction_limits(&route, &*provider.adapter, max_output_tokens).await;
                    let target = compaction_limits.compaction_target(self.auto_compact_percent());
                    // Later rounds reuse what an earlier round already read.
                    // What a summary of the history as it now stands is written from.
                    macro_rules! summary_start {
                        ($fixed_context:expr) => {
                            compaction::SummaryStart {
                                context: &context,
                                attempt,
                                history: &compaction_history,
                                unsaved: unsaved.clone(),
                                fixed_context: $fixed_context,
                                request: messages.clone(),
                                parts: context_compaction::RequestParts {
                                    adapter: provider.adapter.clone(),
                                    route: route.clone(),
                                    messages: Vec::new(),
                                    tools: call_tools.clone(),
                                    max_output_tokens: compaction_limits.request_output,
                                    effort: effort.clone(),
                                    images: images.clone(),
                                },
                                limits: compaction_limits,
                                target,
                                provider: provider.name.clone(),
                                scope,
                                cancellation: &cancellation,
                            }
                        };
                    }
                    'prepare_compaction: loop {
                    if !final_landing_turn && !cancellation.is_cancelled() {
                        plan_reminders.refresh(self, run, attempt, owner).await;
                    }
                    let current_message = |id| {
                        current_transcript_ids.contains(&id)
                            || messages.iter().any(|message| message.id() == id)
                    };
                    let max_output_tokens = compaction_limits.request_output;
                    let prompt_history = context_compaction::covered_summary_projection(&compaction_history);
                    let full_projection = context_compaction::complete_projection(
                        &protected_context,
                        &prompt_history,
                        &messages,
                        &current_transcript_ids,
                        plan_reminders.added(),
                        stop_continuation.as_ref(),
                    );
                    plan_reminders.placed(&full_projection);
                    last_anchor = full_projection.last().map(hull_core::Message::id);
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
                            &mut sent,
                            KeepAttachments::Turn(&current_message),
                        )
                        .await?;
                    let parts = context_compaction::RequestParts {
                        adapter: provider.adapter.clone(),
                        route: route.clone(),
                        messages: outbound_messages,
                        tools: call_tools.clone(),
                        max_output_tokens,
                        effort: effort.clone(),
                        images: images.clone(),
                    };
                    // Never ask the provider to measure the request first: that uploads it twice.
                    // One it refuses as too long is summarized and sent again.
                    let prompt_tokens = parts.prompt_tokens(last_context_tokens, last_context_tool_tokens);
                    // Unknown limits give nothing to summarize ahead of.
                    context_tokens = compaction_limits.known.then_some(prompt_tokens.into());
                    outbound_request = parts.into_request(Some(owner.to_string()));
                    // With an unknown limit, let the request report its own outcome.
                    if summarized
                        || !compaction_limits.known && !context_window_retry_pending
                        || prompt_tokens < target && (!context_window_retry_pending || swapped)
                    {
                        break 'prepare_compaction;
                    }
                    tracing::info!(
                        trigger = if context_window_retry_pending { "provider_rejection" } else { "size" },
                        window = compaction_limits.context_window,
                        target, prompt_tokens, last_context_tokens,
                        content_bytes = ?model_call::context_sizes(outbound_request.messages()).ok(),
                        "starting automatic compaction"
                    );
                    let compacting = self.begin_compaction(project, owner, run, crate::manual_compaction::CompactionEntry::Automatic)?;
                    // One already being written is waited for first; if it frees too little,
                    // fails or no longer fits, the next pass writes one from the whole history.
                    let (pending, fresh) = match self.take_pending_summary(summary_seat, &compaction_history, false) {
                        Some(pending) => (pending, false),
                        None => {
                            summarize_early = false;
                            let fixed_context = context_compaction::complete_projection(
                                &protected_context, &[], &messages, &current_transcript_ids,
                                plan_reminders.added(),
                                stop_continuation.as_ref(),
                            );
                            let pending = self.start_summary(&mut compaction_hooks, summary_start!(fixed_context)).await?;
                            (pending, true)
                        }
                    };
                    match pending.wait(&cancellation).await {
                        Ok(Some(summary)) => {
                            if self.save_summary(run, attempt, owner, summary, &mut compaction_history).await? {
                                plan_reminders.chat_summarized();
                                (swapped, summarized) = (true, fresh);
                                last_context_tokens = None;
                                last_context_tool_tokens = None;
                            } else if fresh {
                                break 'prepare_compaction;
                            }
                        }
                        // Nothing to summarize: send it, and let the provider decide.
                        Ok(None) if fresh => break 'prepare_compaction,
                        Err(error) if fresh || cancellation.is_cancelled() => {
                            let failure = match &error {
                                RuntimeError::Provider(failure) => Some(failure),
                                _ => None,
                            };
                            let kind = failure.map(ProviderError::failure_kind);
                            // A refused request cannot go again as it is, so its summary waits
                            // and retries as any request does.
                            if context_window_retry_pending
                                && !cancellation.is_cancelled()
                                && kind != Some(hull_providers::FailureKind::UnsupportedCapability)
                                && let Some(failure) = failure
                            {
                                // The chat then says what the run waits for.
                                drop(compacting);
                                match self.wait_to_retry(run, route.endpoint(), &mut recovery, failure, false, &cancellation).await {
                                    retry::Waited::Retry => {
                                        final_landing = final_landing_turn;
                                        continue 'generation_turns;
                                    }
                                    retry::Waited::Stopped => {
                                        provider_error = Some(RuntimeError::Provider(ProviderError::Cancelled));
                                        break 'generation_turns;
                                    }
                                    retry::Waited::Failed => {}
                                }
                            } else if matches!(
                                kind,
                                Some(hull_providers::FailureKind::UnsupportedCapability
                                    | hull_providers::FailureKind::Transient)
                            ) {
                                break 'prepare_compaction;
                            }
                            provider_error = Some(error);
                            break 'generation_turns;
                        }
                        Ok(None) => {}
                        Err(error) => tracing::warn!(%error, "early compaction summary failed; writing it again"),
                    }
                    }
                    let early = u64::from(compaction::early_target(target));
                    if context_tokens.is_some_and(|tokens: u64| tokens < early) {
                        summarize_early = true;
                    } else if context_tokens.is_some()
                        && !final_landing_turn
                        && !cancellation.is_cancelled()
                        && !self.has_pending_summary(summary_seat)
                        && std::mem::take(&mut summarize_early)
                    {
                        let fixed_context = context_compaction::complete_projection(
                            &protected_context, &[], &messages, &current_transcript_ids,
                            plan_reminders.added(),
                            stop_continuation.as_ref(),
                        );
                        let pending = self.start_summary(&mut compaction_hooks, summary_start!(fixed_context)).await?;
                        self.keep_pending_summary(summary_seat, pending);
                    }
                    if context_window_retry_pending {
                        if swapped {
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
                            if let Some(usage) = &turn.tokens {
                                let input = usage.input + usage.cache_read.unwrap_or(0) + usage.cache_write.unwrap_or(0);
                                last_context_tokens = usage.context_total.map(|_| input + usage.output);
                                last_context_tool_tokens = usage
                                    .context_total
                                    .map(|_| context_compaction::tool_tokens(&call_tools));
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
                                match self.wait_to_retry(run, route.endpoint(), &mut recovery, provider_failure, activity_started, &cancellation).await {
                                    retry::Waited::Retry => {
                                        final_landing = final_landing_turn;
                                        continue 'generation_turns;
                                    }
                                    retry::Waited::Stopped => {
                                        provider_error = Some(RuntimeError::Provider(ProviderError::Cancelled));
                                        break;
                                    }
                                    retry::Waited::Failed => {}
                                }
                            }
                            // Out of output tokens after tool work: one text-only turn over the
                            // saved results. The cut-off tool call never completed, so it is dropped.
                            if !final_landing_turn
                                && (completed_auto_skill || tool_round > 1)
                                && !cancellation.is_cancelled()
                                && matches!(&error, RuntimeError::Provider(ProviderError::MaxTokens { .. }))
                            {
                                let note = Message::from_text(Role::System, OUTPUT_LIMIT);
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
                    // A follow-up with nothing left to do ends blank and owes no answer while its
                    // work waits on something else. A request that joined it is still owed one.
                    if follow_up
                        && turn.tool_calls.is_empty() && turn.text.trim().is_empty()
                        && let Some(task) = task
                    {
                        owes_nothing = self
                            .store_call(move |store| {
                                Ok(store.joined_tasks(run)?.is_empty()
                                    && store.work_is_waiting(run, task)?)
                            })
                            .await?;
                    }
                    // A blank close that would fail the work gets one chance to answer whoever is waiting.
                    if !final_landing_turn
                        && turn.tool_calls.is_empty() && turn.text.trim().is_empty()
                        && !owes_nothing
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
                            // A finished answer goes out before anything new is read. What is
                            // waiting gets the next turn at once.
                            response::ProviderResponseAction::Stop => break,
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
                            sole_request: (!joined && messages.len() == 1).then(|| messages[0].id()),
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
                            triaged: &mut triaged,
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
            // However the loop ended, nothing more joins this turn: a late steer or quick
            // reply leaves its message to get its own.
            *active_run.steering_gate.lock().await = false;
            active_run.replies.cancel();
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
                let parts = context_compaction::RequestParts {
                    adapter: provider.adapter.clone(),
                    route: route.clone(),
                    messages: Vec::new(),
                    tools: Default::default(),
                    max_output_tokens: limits.request_output,
                    effort: effort.clone(),
                    images: Vec::new(),
                };
                if let Some(error) = prompt_context::instruction_budget_error(
                    prompt_layers,
                    &parts,
                    limits.input_limit(),
                ) {
                    provider_error = Some(error);
                }
            }
            let prompt_blocked = matches!(provider_error, Some(RuntimeError::PromptBlocked(_)));
            // How a cancelled turn ends: quitting Hull interrupts it, anything else stopped it.
            let stopped = || {
                if active_run.quit.load(std::sync::atomic::Ordering::Acquire) {
                    generation_finalization::Outcome::Interrupted
                } else {
                    generation_finalization::Outcome::Cancelled
                }
            };
            let mut outcome = if cancellation.is_cancelled()
                || matches!(
                    provider_error,
                    Some(RuntimeError::Provider(ProviderError::Cancelled))
                ) {
                stopped()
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
            ) || (!final_text.is_empty() && (outcome.was_cancelled() || prompt_blocked))
            {
                let message = Message::from_text(Role::Assistant, final_text.clone())
                    .with_reasoning_summary(&final_reasoning);
                // A follow-up that found nothing left to do adds no reply to the chat, and neither
                // does a triage turn that has answered its question.
                let silent = final_text.trim().is_empty() && (follow_up || triaged);
                let saved = if silent {
                    Ok(())
                } else {
                    self.persist_transcript(run, attempt, message.clone()).await
                };
                match saved {
                    Ok(()) => final_assistant_message = Some(message),
                    Err(error) => outcome = generation_finalization::Outcome::Failed(error),
                }
            }
            if matches!(outcome, generation_finalization::Outcome::Completed)
                && !cancellation.is_cancelled()
                && !(owes_nothing && final_text.trim().is_empty())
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
                outcome = stopped();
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
                outcome = stopped();
            }
            if outcome.was_cancelled() {
                self.discard_pending_summary((project, owner));
                self.discard_side_replies(|seat| seat == (project, owner));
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
                    joined_tasks.retain(|joined| {
                        !released_messages
                            .iter()
                            .any(|message| message.work.is_some_and(|(_, task)| task == *joined))
                    });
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
/// A message that opens with `/name` passes the rest of it as the skill's arguments.
fn skill_load_call(name: String, text: &str) -> Option<hull_core::ToolCall> {
    let arguments = text
        .trim_start()
        .strip_prefix('/')
        .and_then(|text| text.strip_prefix(&name))
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map_or("", str::trim);
    let mut input = serde_json::json!({ "name": name });
    if !arguments.is_empty() {
        input["arguments"] = arguments.into();
    }
    let id = hull_core::ToolCallId::new();
    let provider_id =
        hull_core::ProviderCallId::new(format!("call_{}", id.as_uuid().simple())).ok()?;
    Some(
        hull_core::ToolCall::new(id, "skill", input)
            .ok()?
            .with_provider_call_id(provider_id),
    )
}
