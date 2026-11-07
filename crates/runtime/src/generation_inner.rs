use super::{
    ActiveRun, AttemptRouteSnapshot, AttemptState, CommandId, ContentBlock, GenerateOutcome,
    Message, MessageId, NativeSearchContext, PRICE_CATALOG_REVISION, ProviderError, Role, RunState,
    Runtime, RuntimeError, SeatTurnLimit, StoreError, TerminalReason, Timestamp,
    ToolCallActivityStage, ToolDispatchMode, ToolOutcome, ToolResult, UsageRecord, UsageRoute,
    UsageStatus, calculate_usage_cost, context_compaction, generation_activation,
    generation_finalization, generation_payload, hook_runtime, hooks, is_route_fallback_error,
    loop_stop, merge_usage, prompt_context, tool_call_activity_outcome, tool_failure_loop,
    turn_loop, usage_counts_overflow,
};
use std::sync::atomic::Ordering;

mod context;
mod model_call;
mod setup;
mod tool_turn;

impl Runtime {
    #[allow(
        clippy::too_many_lines,
        reason = "Generation lifecycle ordering remains centralized while route preparation and admission are extracted as phases."
    )]
    #[tracing::instrument(
        name = "runtime.run",
        skip_all,
        fields(
            run_id = %input.run,
            attempt_id = %input.attempt,
            task_id = %input.task,
            project_id = %input.scope.project(),
            seat_id = %input.owner,
            route_id = %input.route_id.as_str(),
        )
    )]
    pub(super) async fn generate_inner(
        &self,
        input: generation_payload::GenerateInnerInput,
    ) -> Result<GenerateOutcome, RuntimeError> {
        let mut activation = match generation_activation::activate(self, input).await? {
            generation_activation::ActivationResult::Handled(outcome) => return Ok(outcome),
            generation_activation::ActivationResult::Started(activation) => *activation,
        };
        let prompt_messages =
            prompt_context::prepare_generation_instructions(self, &mut activation).await?;
        let (prompt_veto, mut pre_dispatch_error) = setup::prepare(self, &mut activation).await?;
        let generation_activation::GenerationActivation {
            _tool_activity,
            run,
            attempt: _,
            scope,
            owner,
            route_source,
            messages,
            max_output_tokens,
            effort,
            retry_interrupted,
            tool_dispatch,
            rewrite_pin,
            seat_message,
            has_tools,
            candidate_routes,
            admission_receipt,
            context,
            lease,
            transcript_history,
            prior_chat_history,
            prior_transcript_sequence,
            default_system_message,
            default_system_is_persisted,
            holder_for_lease,
            start_receipt,
            cancellation,
            finalization,
            active_run,
            _active_guard,
            heartbeat,
        } = activation;
        let operation_ref = scope.project();

        // This guard belongs to the user message, not an individual provider route. Keep it
        // outside the candidate loop so route fallback cannot reset repeated-failure counts.
        let mut tool_failure_loop = tool_failure_loop::ToolFailureLoop::default();
        let mut loop_stop_requested = false;
        let mut max_turns_stop_requested = false;
        for (route_index, (attempt, route, provider)) in candidate_routes.iter().enumerate() {
            let attempt = *attempt;
            let route = route.clone();
            let provider = provider.clone();
            let provider_name = provider.name.clone();
            let model_name = route.model.clone();

            let project = scope.project();
            let mut pre_dispatch_error = pre_dispatch_error.take();
            let tool_schemas = setup::prepare_tool_schemas(
                self,
                project,
                has_tools,
                pre_dispatch_error.is_none(),
                lease.fence,
            )
            .await?;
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
            let configured_limit = if pre_dispatch_error.is_some() || seat_message.is_some() {
                SeatTurnLimit::Unlimited
            } else {
                self.store_call(move |store| store.seat_turn_limit(owner))
                    .await?
                    .unwrap_or(SeatTurnLimit::Unlimited)
            };
            let turn_limit = match configured_limit {
                SeatTurnLimit::Limited(limit) => Some(limit),
                SeatTurnLimit::Unlimited => None,
            };
            let mut turn_loop = turn_loop::TurnLoop::new(turn_limit);
            let mut final_text = String::new();
            let mut tokens = None;
            let mut usage_aggregation_overflowed = false;
            let mut every_provider_turn_reported_usage = true;
            let mut provider_error = None;
            let mut context_window_retry_used = false;
            let mut context_window_retry_pending = false;
            let mut context_window_retry_original = None;
            let mut retry_call_kind = None;
            let mut completed_work_landing = None;
            let mut generation_activity_started = false;
            let mut generation_tool_activity_started = false;
            let mut committed_turn = false;
            let mut stop_continuation_used = false;
            let mut awaiting_user_answer = false;
            let mut stopped_for_takeover = false;
            let mut todo_nudge_sent = false;
            let generation_result: Result<(), RuntimeError> = if let Some(error) =
                pre_dispatch_error.take()
            {
                Err(error)
            } else {
                async {
                conversation.insert(0, default_system_message.clone());
                let context::CompactionContext {
                    protected_messages: mut protected_context,
                    history: mut compaction_history,
                } = context::prepare_compaction_context(
                    &conversation,
                    &projected_transcript,
                    &prior_chat_history,
                    &raw_projected_transcript,
                );
                let mut todo_nudge = None;
                if let Some(reason) = &prompt_veto {
                    final_text = format!("Prompt blocked by configured hook: {reason}");
                    return Ok(());
                }
                'generation_turns: loop {
                    let completed_landing = completed_work_landing.take();
                    let completed_work_landing_turn = completed_landing.is_some();
                    let call_kind = if completed_landing.is_some() {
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
                    if call_kind == turn_loop::CallKind::ToolEnabled
                        && has_tools
                        && tool_dispatch != ToolDispatchMode::Disabled
                        && !todo_nudge_sent
                        && !cancellation.is_cancelled()
                    {
                        let nudge = self
                            .unfinished_todo_nudge(project, owner)
                            .await
                            .map_err(|error| {
                                RuntimeError::SavedPlanRefreshFailed(Box::new(error))
                            })?;
                        if !cancellation.is_cancelled()
                            && let Some(nudge) = nudge
                        {
                            conversation.push(nudge.clone());
                            todo_nudge = Some(nudge);
                            todo_nudge_sent = true;
                        }
                    }
                    if let Some(pin) = &rewrite_pin {
                        self.validate_user_model_rewrite_pin(pin).await?;
                    }
                    let call_tools = if call_kind == turn_loop::CallKind::Landing {
                        Vec::new()
                    } else {
                        tool_schemas.clone()
                    };
                    let call_output_tokens = if call_kind == turn_loop::CallKind::Landing {
                        Some(
                            max_output_tokens
                                .unwrap_or(turn_loop::LANDING_OUTPUT_TOKEN_LIMIT)
                                .min(turn_loop::LANDING_OUTPUT_TOKEN_LIMIT),
                        )
                    } else {
                        max_output_tokens
                    };
                    let mut compaction_applied = false;
                    'prepare_compaction: {
                    if completed_work_landing_turn {
                        break 'prepare_compaction;
                    }
                    let compaction_limits = context_compaction::CompactionLimits::for_model(
                        &route.model,
                        call_output_tokens,
                    );
                    let effective_history =
                        context_compaction::covered_summary_projection(&compaction_history);
                    let effective_hook_call_ids =
                        hook_runtime::hook_audit_call_ids(&effective_history);
                    let prompt_history = effective_history
                        .iter()
                        .filter(|message| {
                            !hook_runtime::is_hook_audit_message(
                                message,
                                &effective_hook_call_ids,
                            )
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    let full_projection = context_compaction::complete_projection(
                        &protected_context,
                        &prompt_history,
                        &messages,
                        &raw_projected_transcript,
                        todo_nudge.as_ref(),
                    );
                    conversation.clone_from(&full_projection);
                    let has_existing_summary = prompt_history
                        .iter()
                        .any(|message| message.covered_up_to().is_some());
                    let request_count = context_compaction::count_request_input(
                        context_compaction::CountRequest {
                            adapter: provider.adapter.clone(),
                            route: route.clone(),
                            messages: conversation.clone(),
                            tools: call_tools.clone(),
                            max_output_tokens: call_output_tokens,
                            effort,
                        },
                        cancellation.clone(),
                    )
                    .await?;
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
                                        max_output_tokens: call_output_tokens,
                                        effort,
                                    },
                                    protected_context: protected_context.clone(),
                                    history: compaction_history.clone(),
                                    prompt_history: prompt_history.clone(),
                                    recent_token_target: compaction_limits.recent_target,
                                },
                                cancellation.clone(),
                            )
                            .await?;
                            let Some((source_prefix, recent)) = split else {
                                break 'prepare_compaction;
                            };
                            if source_prefix.is_empty() {
                                provider_error = Some(RuntimeError::ContextWindowExceeded);
                                break 'generation_turns;
                            }
                            let mut summary_source = source_prefix.clone();
                            context_compaction::prune_old_tool_outputs(&mut summary_source);
                            let what_to_keep = compaction_hooks.prepare(
                                self, &context, attempt, &source_prefix,
                                &mut transcript_sequence, cancellation.clone(), operation_ref,
                            ).await?;
                            let summary_result = self
                                .summarize_history_prefix(context_compaction::SummaryRequest {
                                    run,
                                    attempt,
                                    route: route.clone(),
                                    adapter: provider.adapter.clone(),
                                    older: summary_source,
                                    limits: compaction_limits,
                                    effort,
                                    what_to_keep,
                                    cancellation: cancellation.clone(),
                                    dispatch_context: crate::dispatch_certainty::ProviderDispatchContext::Store {
                                        project,
                                        seat: owner,
                                        fence: lease.fence,
                                        certainty: crate::dispatch_certainty::DispatchCertainty::Track,
                                    },
                                })
                                .await;
                            let (summary, summary_usage) = match summary_result {
                                Ok(result) => result,
                                Err(failure) => {
                                    let context_compaction::SummaryFailure { error, usage } =
                                        *failure;
                                    every_provider_turn_reported_usage &= usage.is_some();
                                    usage_aggregation_overflowed |=
                                        usage_counts_overflow(tokens.as_ref(), usage.as_ref());
                                    tokens = merge_usage(tokens, usage);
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
                            every_provider_turn_reported_usage &= summary_usage.is_some();
                            usage_aggregation_overflowed |=
                                usage_counts_overflow(tokens.as_ref(), summary_usage.as_ref());
                            tokens = merge_usage(tokens, summary_usage);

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
                                &raw_projected_transcript,
                                todo_nudge.as_ref(),
                            );
                            let compacted_count = context_compaction::count_request_input(
                                context_compaction::CountRequest {
                                    adapter: provider.adapter.clone(),
                                    route: route.clone(),
                                    messages: compacted.clone(),
                                    tools: call_tools.clone(),
                                    max_output_tokens: call_output_tokens,
                                    effort,
                                },
                                cancellation.clone(),
                            )
                            .await?;
                            let Some(compacted_count) = compacted_count else {
                                break 'prepare_compaction;
                            };
                            if compaction_limits.budget(compacted_count).needs_compaction {
                                provider_error = Some(RuntimeError::ContextWindowExceeded);
                                break 'generation_turns;
                            }
                            let persist_result = self.persist_compaction_summary(
                                project,
                                run,
                                attempt,
                                transcript_sequence.saturating_add(1),
                                summary_message.clone(),
                                lease.fence,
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
                    if completed_work_landing_turn {
                        context_window_retry_pending = false;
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
                    let turn = match model_call::run(
                        self,
                        model_call::ProviderCallInput {
                            run,
                            attempt,
                            route: &route,
                            adapter: &provider.adapter,
                            conversation: &conversation,
                            tools: &call_tools,
                            max_output_tokens: call_output_tokens,
                            effort,
                            cancellation: &cancellation,
                            project,
                            owner,
                            fence: lease.fence,
                            call_kind,
                            completed_landing,
                        },
                        model_call::ProviderCallState {
                            final_text: &mut final_text,
                            tokens: &mut tokens,
                            usage_aggregation_overflowed: &mut usage_aggregation_overflowed,
                            every_provider_turn_reported_usage:
                                &mut every_provider_turn_reported_usage,
                            generation_activity_started: &mut generation_activity_started,
                            generation_tool_activity_started: &mut generation_tool_activity_started,
                            context_window_retry_used: &mut context_window_retry_used,
                            context_window_retry_pending: &mut context_window_retry_pending,
                            context_window_retry_original: &mut context_window_retry_original,
                            retry_call_kind: &mut retry_call_kind,
                        },
                    )
                    .await
                    {
                        model_call::ProviderCallOutcome::Turn(turn) => turn,
                        model_call::ProviderCallOutcome::Retry => {
                            continue 'generation_turns;
                        }
                        model_call::ProviderCallOutcome::Failed(error) => {
                            provider_error = Some(error);
                            break;
                        }
                    };
                    if call_kind == turn_loop::CallKind::Landing {
                        if !turn.tool_calls.is_empty() {
                            let notice = if completed_work_landing_turn {
                                format!(
                                    "Work was completed before this final landing turn. The response proposed {} tool call(s), but tools were unavailable and none were dispatched. Start a new turn if more work is needed.",
                                    turn.tool_calls.len()
                                )
                            } else {
                                format!(
                                    "Unattended turn limit reached. The final response requested {} tool call(s), but none were dispatched. Start a new turn if more work is needed.",
                                    turn.tool_calls.len()
                                )
                            };
                            let note = Message::new(
                                MessageId::new(),
                                Role::System,
                                vec![ContentBlock::Text {
                                    text: notice,
                                }],
                            );
                            transcript_sequence = transcript_sequence.saturating_add(1);
                            self.persist_transcript(
                                project,
                                run,
                                attempt,
                                transcript_sequence,
                                note,
                                lease.fence,
                                operation_ref,
                            )
                            .await?;
                        }
                        final_text = turn.text;
                        if !completed_work_landing_turn {
                            max_turns_stop_requested = true;
                        }
                        if !turn.tool_calls.is_empty() {
                            provider_error = Some(if completed_work_landing_turn {
                                RuntimeError::TextOnlyToolCall
                            } else {
                                RuntimeError::ToolRoundLimit
                            });
                        } else if !completed_work_landing_turn {
                            provider_error = Some(RuntimeError::ToolRoundLimit);
                        }
                        break;
                    }
                    if turn.tool_calls.is_empty() {
                        final_text = turn.text;
                        if call_kind == turn_loop::CallKind::ToolEnabled
                            && tool_dispatch != ToolDispatchMode::Disabled
                            && let Some(paths) = self.hook_paths_for_project(scope.project())
                            && let Some(reason) = self
                                .run_stop_hooks(
                                    &paths,
                                    &context,
                                    attempt,
                                    serde_json::json!({
                                        "last_assistant_message": &final_text,
                                        "stop_hook_active": stop_continuation_used,
                                    }),
                                    &mut transcript_sequence,
                                    cancellation.clone(),
                                    operation_ref,
                                )
                                .await?
                        {
                            let control_project = project;
                            let control_seat = owner;
                            let generation = lease.fence.generation;
                            let now = Timestamp::from_utc(chrono::Utc::now());
                            let human_has_control = self
                                .store_call(move |store| {
                                    store
                                        .human_control_lease(
                                            control_project,
                                            control_seat,
                                            now,
                                        )
                                        .map(|lease| {
                                            lease.is_some_and(|lease| {
                                                lease.generation == generation
                                            })
                                        })
                                })
                                .await?;
                            if human_has_control {
                                stopped_for_takeover = true;
                                break;
                            }
                            if !stop_continuation_used
                                && turn_loop.can_reserve_continuation_round()
                                && !cancellation.is_cancelled()
                            {
                                let continuation = Message::new(
                                    MessageId::new(),
                                    Role::System,
                                    vec![ContentBlock::Text {
                                        text: format!(
                                            "Stop hook requested one bounded continuation. Reason: {}",
                                            hooks::redact_sensitive_text(&reason)
                                        ),
                                    }],
                                );
                                transcript_sequence = transcript_sequence.saturating_add(1);
                                match self.persist_transcript(
                                    project,
                                    run,
                                    attempt,
                                    transcript_sequence,
                                    continuation.clone(),
                                    lease.fence,
                                    operation_ref,
                                )
                                .await
                                {
                                    Ok(_) => {}
                                    Err(RuntimeError::Store(StoreError::HumanControlActive)) => {
                                        stopped_for_takeover = true;
                                        break;
                                    }
                                    Err(error) => return Err(error),
                                }
                                conversation.push(continuation.clone());
                                protected_context.push(continuation);
                                turn_loop.record_tool_round();
                                stop_continuation_used = true;
                                continue;
                            }
                            let mut diagnostics = Vec::new();
                            self.persist_hook_diagnostic(
                                &context,
                                attempt,
                                &mut transcript_sequence,
                                "Stop hook",
                                "continuation was not admitted because the remaining turn budget is exhausted",
                                &mut diagnostics,
                                operation_ref,
                            )
                            .await?;
                        }
                        break;
                    }
                    let should_stop_generation = tool_turn::run(
                        self,
                        tool_turn::ToolTurnInput {
                            turn,
                            tool_dispatch,
                            project,
                            run,
                            attempt,
                            context: &context,
                            owner,
                            fence: lease.fence,
                            operation_ref,
                            provider_adapter: &provider.adapter,
                            route: &route,
                            request_tool_names: &request_tool_names,
                            cancellation: &cancellation,
                        },
                        tool_turn::ToolTurnState {
                            transcript_sequence: &mut transcript_sequence,
                            committed_turn: &mut committed_turn,
                            compaction_history: &mut compaction_history,
                            conversation: &mut conversation,
                            completed_work_landing: &mut completed_work_landing,
                            provider_error: &mut provider_error,
                            tool_failure_loop: &mut tool_failure_loop,
                            loop_stop_requested: &mut loop_stop_requested,
                            awaiting_user_answer: &mut awaiting_user_answer,
                            final_text: &mut final_text,
                            protected_context: &mut protected_context,
                            turn_loop: &mut turn_loop,
                        },
                    )
                    .await?;
                    if should_stop_generation {
                        break 'generation_turns;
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
            if cancellation.is_cancelled() || provider_cancelled {
                active_run.provider_stopped.store(true, Ordering::Release);
                active_run.provider_stopped_notify.notify_waiters();
                #[cfg(test)]
                self.hold_test_gate(&self.inner.generation_after_provider_stop_hook)
                    .await;
            }
            let finalization_guard = finalization.lock().await;

            let cancelled = cancellation.is_cancelled();
            let cancellation_committed = active_run.cancellation_committed.load(Ordering::Acquire);
            let effect_uncertain =
                matches!(provider_error, Some(RuntimeError::EffectOutcomeUncertain));
            let predispatch_failure = provider_error
                .as_ref()
                .is_some_and(crate::dispatch_certainty::is_pre_dispatch_failure);
            let takeover_finished = stopped_for_takeover && !cancelled && !provider_cancelled;
            let was_cancelled = cancelled || provider_cancelled || stopped_for_takeover;
            let mut completed =
                provider_error.is_none() && (!loop_stop_requested || awaiting_user_answer);
            let mut finalization_error = None;
            let mut final_assistant_artifact = None;
            let mut source_work_item = None;
            let max_tokens_text_fallback = !generation_tool_activity_started
                && matches!(
                    provider_error.as_ref(),
                    Some(RuntimeError::Provider(ProviderError::MaxTokens { .. }))
                );
            let may_fallback = route_index + 1 < candidate_routes.len()
                && !was_cancelled
                && !cancellation_committed
                && !effect_uncertain
                && !committed_turn
                && (!generation_activity_started || max_tokens_text_fallback)
                && provider_error.as_ref().is_some_and(is_route_fallback_error);
            let mut attempt_settled_for_fallback = false;
            if may_fallback {
                let cost = (!usage_aggregation_overflowed && every_provider_turn_reported_usage)
                    .then_some(tokens)
                    .flatten()
                    .and_then(|usage| calculate_usage_cost(&provider.name, &route.model, usage));
                let usage = UsageRecord {
                    report_key: format!("provider-attempt-{route_index}"),
                    run,
                    attempt,
                    scope,
                    seat: owner,
                    route: UsageRoute {
                        provider: provider.name.clone(),
                        model: route.model.clone(),
                        price_catalog_revision: Some(PRICE_CATALOG_REVISION.to_owned()),
                    },
                    tokens,
                    cost,
                    status: if tokens.is_some() {
                        UsageStatus::ProviderReported
                    } else {
                        UsageStatus::Unknown
                    },
                    terminal_reason: TerminalReason::Failed,
                };
                if let Err(error) = self
                    .store_call(move |store| {
                        store.record_usage(CommandId::new(), usage, lease.fence.seat)
                    })
                    .await
                {
                    finalization_error.get_or_insert(error);
                }
                if finalization_error.is_none() {
                    let failed_attempt = attempt;
                    let failure_detail =
                        generation_finalization::provider_failure_detail(provider_error.as_ref());
                    if let Err(error) = self
                        .store_call(move |store| {
                            if let Some(detail) = failure_detail {
                                store.fail_attempt_with_detail(
                                    CommandId::new(),
                                    run,
                                    failed_attempt,
                                    detail,
                                    lease.fence,
                                )
                            } else {
                                store.transition_attempt(
                                    CommandId::new(),
                                    run,
                                    failed_attempt,
                                    AttemptState::Failed,
                                    lease.fence,
                                )
                            }
                        })
                        .await
                    {
                        finalization_error.get_or_insert(error);
                    } else {
                        attempt_settled_for_fallback = true;
                    }
                }
                if finalization_error.is_none() && !cancellation.is_cancelled() {
                    let (next_attempt, next_route, next_provider) =
                        &candidate_routes[route_index + 1];
                    let next_snapshot = AttemptRouteSnapshot {
                        provider: next_provider.name.clone(),
                        route: next_route.id.as_str().to_owned(),
                        model: next_route.model.clone(),
                        source_revision: route_source.clone(),
                        credential_ref: None,
                    };
                    let next_attempt_id = *next_attempt;
                    match self
                        .store_call(move |store| {
                            store.validate_owner(
                                lease.fence,
                                Timestamp::from_utc(chrono::Utc::now()),
                            )?;
                            store.start_attempt_with_dispatch_tracking(
                                CommandId::new(),
                                run,
                                next_attempt_id,
                                next_snapshot,
                                lease.fence,
                            )
                        })
                        .await
                    {
                        Ok(_) => {
                            self.inner.tool_activity.set_attempt(run, next_attempt_id);
                            let next_active = ActiveRun {
                                cancellation: cancellation.clone(),
                                fence: lease.fence,
                                project: active_run.project,
                                attempt: Some(next_attempt_id),
                                cancellation_committed: active_run.cancellation_committed.clone(),
                                cancellation_receipt: active_run.cancellation_receipt.clone(),
                                terminal_persisted: active_run.terminal_persisted.clone(),
                                provider_stopped: active_run.provider_stopped.clone(),
                                provider_stopped_notify: active_run.provider_stopped_notify.clone(),
                                generation_finished: active_run.generation_finished.clone(),
                                cancel_waiters: active_run.cancel_waiters.clone(),
                                finalization: active_run.finalization.clone(),
                            };
                            if let Ok(mut active) = self.inner.active.lock() {
                                active.insert(run, next_active);
                            } else {
                                finalization_error.get_or_insert(RuntimeError::StoreWorkerFailed);
                            }
                        }
                        Err(error) => {
                            finalization_error.get_or_insert(error);
                        }
                    }
                }
                if finalization_error.is_none() && !cancellation.is_cancelled() {
                    drop(finalization_guard);
                    continue;
                }
            }

            if completed && !was_cancelled {
                transcript_sequence = transcript_sequence.saturating_add(1);
                let message = Message::new(
                    MessageId::new(),
                    Role::Assistant,
                    vec![ContentBlock::Text {
                        text: final_text.clone(),
                    }],
                );
                match self
                    .persist_transcript(
                        project,
                        run,
                        attempt,
                        transcript_sequence,
                        message,
                        lease.fence,
                        operation_ref,
                    )
                    .await
                {
                    Ok(artifact) => final_assistant_artifact = Some(artifact),
                    Err(error) => {
                        completed = false;
                        finalization_error = Some(error);
                    }
                }
            }
            if completed
                && !was_cancelled
                && finalization_error.is_none()
                && !default_system_is_persisted
                && let Err(error) = self
                    .persist_transcript(
                        project,
                        run,
                        attempt,
                        0,
                        default_system_message.clone(),
                        lease.fence,
                        operation_ref,
                    )
                    .await
            {
                completed = false;
                finalization_error = Some(error);
            }

            let terminal_reason = if was_cancelled {
                TerminalReason::Cancelled
            } else if effect_uncertain
                || (loop_stop_requested && !awaiting_user_answer)
                || predispatch_failure
            {
                TerminalReason::Interrupted
            } else if completed {
                TerminalReason::Completed
            } else {
                TerminalReason::Failed
            };
            if !attempt_settled_for_fallback {
                let cost = (!usage_aggregation_overflowed && every_provider_turn_reported_usage)
                    .then_some(tokens)
                    .flatten()
                    .and_then(|usage| calculate_usage_cost(&provider_name, &model_name, usage));
                let usage = UsageRecord {
                    report_key: "provider-final".to_owned(),
                    run,
                    attempt,
                    scope,
                    seat: owner,
                    route: UsageRoute {
                        provider: provider_name,
                        model: model_name,
                        price_catalog_revision: Some(PRICE_CATALOG_REVISION.to_owned()),
                    },
                    tokens,
                    cost,
                    status: if tokens.is_some() {
                        UsageStatus::ProviderReported
                    } else {
                        UsageStatus::Unknown
                    },
                    terminal_reason,
                };
                if let Err(error) = self
                    .store_call(move |store| {
                        store.record_usage(CommandId::new(), usage, lease.fence.seat)
                    })
                    .await
                {
                    completed = false;
                    finalization_error.get_or_insert(error);
                }
            }

            if completed
                && finalization_error.is_none()
                && final_assistant_artifact.is_some()
                && !was_cancelled
                && !cancellation_committed
                && !effect_uncertain
                && !loop_stop_requested
                && !max_turns_stop_requested
                && !predispatch_failure
                && !awaiting_user_answer
                && !cancellation.is_cancelled()
                && let Some(evidence) = final_assistant_artifact
            {
                match generation_finalization::source_work_to_complete(
                    self,
                    project,
                    context.task,
                    run,
                    attempt,
                    lease.fence,
                )
                .await
                {
                    Ok(item) => source_work_item = item.map(|item| (item, evidence)),
                    Err(error) => {
                        completed = false;
                        finalization_error.get_or_insert(error);
                    }
                }
            }

            if loop_stop_requested
                && !awaiting_user_answer
                && !was_cancelled
                && !cancellation_committed
                && !effect_uncertain
            {
                let stop =
                    loop_stop::repeated_tool_failure(scope, run, attempt, owner, lease.fence);
                match self
                    .store_call(move |store| store.stop_run_with_decision(stop))
                    .await
                {
                    Ok(_) => active_run.terminal_persisted.store(true, Ordering::Release),
                    Err(error) => {
                        finalization_error.get_or_insert(error);
                    }
                }
            } else if max_turns_stop_requested
                && !awaiting_user_answer
                && !was_cancelled
                && !cancellation_committed
                && !effect_uncertain
            {
                let stop = loop_stop::max_turns(scope, run, attempt, owner, lease.fence);
                match self
                    .store_call(move |store| store.stop_run_with_decision(stop))
                    .await
                {
                    Ok(_) => active_run.terminal_persisted.store(true, Ordering::Release),
                    Err(error) => {
                        finalization_error.get_or_insert(error);
                    }
                }
            } else if let Some(error) = generation_finalization::persist_terminal_state(
                self,
                generation_finalization::TerminalStateInput {
                    run,
                    attempt,
                    fence: lease.fence,
                    transition: if cancellation_committed {
                        generation_finalization::TerminalTransition::CancellationAlreadyCommitted
                    } else if attempt_settled_for_fallback {
                        generation_finalization::TerminalTransition::FallbackSettled(
                            if was_cancelled {
                                RunState::Cancelled
                            } else if effect_uncertain {
                                RunState::Uncertain
                            } else {
                                RunState::Failed
                            },
                        )
                    } else {
                        let attempt = if was_cancelled {
                            AttemptState::Cancelled
                        } else if effect_uncertain || predispatch_failure {
                            AttemptState::Interrupted
                        } else if completed {
                            AttemptState::Completed
                        } else {
                            AttemptState::Failed
                        };
                        let failure_detail = if attempt == AttemptState::Failed {
                            generation_finalization::provider_failure_detail(
                                provider_error.as_ref(),
                            )
                        } else {
                            None
                        };
                        generation_finalization::TerminalTransition::AttemptAndRun {
                            attempt,
                            run: if was_cancelled {
                                RunState::Cancelled
                            } else if effect_uncertain {
                                RunState::Uncertain
                            } else if predispatch_failure {
                                RunState::Interrupted
                            } else if completed && finalization_error.is_none() {
                                RunState::Completed
                            } else {
                                RunState::Failed
                            },
                            failure_detail,
                        }
                    },
                },
                &active_run,
            )
            .await
            {
                finalization_error.get_or_insert(error);
            }
            if active_run.terminal_persisted.load(Ordering::Acquire)
                && completed
                && finalization_error.is_none()
                && !was_cancelled
                && !cancellation_committed
                && !effect_uncertain
                && !loop_stop_requested
                && !max_turns_stop_requested
                && !predispatch_failure
                && !awaiting_user_answer
                && !cancellation.is_cancelled()
                && let Some((item, evidence)) = source_work_item
                && let Err(error) = generation_finalization::complete_source_work(
                    self,
                    project,
                    context.task,
                    item,
                    lease.fence,
                    evidence,
                )
                .await
            {
                finalization_error.get_or_insert(error);
            }
            heartbeat.stop().await;
            let release_holder = holder_for_lease;
            let release_project = project;
            if let Err(error) = self
                .store_call(move |store| {
                    store.release_owner(release_project, lease.fence, &release_holder)
                })
                .await
            {
                finalization_error.get_or_insert(error);
            }

            if was_cancelled && !takeover_finished {
                return Err(RuntimeError::Provider(ProviderError::Cancelled));
            }
            if let Some(error) = finalization_error {
                return Err(error);
            }
            if let Some(error) = provider_error {
                return Err(error);
            }
            return Ok(GenerateOutcome::Submitted(if retry_interrupted {
                start_receipt
            } else {
                admission_receipt
            }));
        }
        Err(RuntimeError::Provider(ProviderError::Transient))
    }
}
