//! Explicit, user-requested compaction over a completed seat transcript.

use crate::{
    Runtime, RuntimeError,
    context_compaction::{
        CompactionLimits, CountRequest, SplitRequest, SummaryRequest, split_for_compaction,
    },
    transcript_artifacts::ManualCompactionSummaryWriteRequest,
};
use hull_core::{
    AttemptId, CommandId, Message, OwnerFence, ProjectId, RunId, Scope, SeatId, TerminalReason,
    TokenUsage, UsageRecord, UsageRoute, UsageStatus,
};
use hull_providers::{Capability, Provider, ProviderEffort, RouteId};
use hull_store::ManualContextCheckpointSourceSnapshot;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Inputs for one explicit compaction command.
#[derive(Clone, Debug)]
pub struct CompactContextInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub owner: OwnerFence,
    pub route: RouteId,
    pub what_to_keep: Option<String>,
    pub effort: Option<ProviderEffort>,
    pub max_output_tokens: Option<u32>,
    pub cancellation: CancellationToken,
}

struct PreparedManualCompaction {
    route: crate::Route,
    adapter: Arc<dyn Provider>,
    source: ManualContextCheckpointSourceSnapshot,
    older: Vec<Message>,
    limits: CompactionLimits,
}

struct CompactionPrefixInput<'a> {
    cancellation: &'a CancellationToken,
    route: &'a crate::Route,
    adapter: Arc<dyn Provider>,
    history: Vec<Message>,
    limits: CompactionLimits,
    effort: Option<ProviderEffort>,
}

impl Runtime {
    /// Summarizes an older transcript prefix and appends the summary as a transcript message.
    ///
    /// # Errors
    /// Returns an error if the seat is active or controlled, the provider cannot summarize the
    /// selected history, cancellation is requested, or the transcript cannot be saved.
    pub async fn compact_context(&self, input: CompactContextInput) -> Result<usize, RuntimeError> {
        let _runtime_operation = self.begin_public_operation()?;
        self.reconcile_project_startup(input.project, crate::DEFAULT_STARTUP_RECOVERY_LIMIT)
            .await?;
        ensure_not_cancelled(&input.cancellation)?;

        let prepared = self.prepare_manual_compaction(&input).await?;
        let (summary, summary_usage) = self
            .summarize_history_prefix(SummaryRequest {
                run: prepared.source.source_run(),
                attempt: prepared.source.source_attempt(),
                route: prepared.route.clone(),
                adapter: prepared.adapter,
                older: prepared.older.clone(),
                limits: prepared.limits,
                effort: input.effort,
                what_to_keep: input.what_to_keep,
                cancellation: input.cancellation.clone(),
                dispatch_context: crate::dispatch_certainty::ProviderDispatchContext::Store {
                    project: input.project,
                    seat: input.seat,
                    fence: input.owner,
                    certainty:
                        crate::dispatch_certainty::DispatchCertainty::CompletedManualCompaction,
                },
            })
            .await
            .map_err(|failure| failure.error)?;
        ensure_not_cancelled(&input.cancellation)?;

        let usage = self
            .prepare_manual_compaction_usage(
                input.project,
                input.seat,
                &prepared.source,
                &prepared.route,
                summary_usage,
            )
            .await?;
        let covered_message_count = prepared.older.len();
        let covered_through = prepared
            .older
            .last()
            .map(Message::id)
            .ok_or(RuntimeError::ContextCompactionUnavailable)?;
        let summary = summary.with_covered_up_to(covered_through);
        let sequence = prepared
            .source
            .transcript_snapshot()
            .high_water
            .map_or(Some(0), |high_water| high_water.checked_add(1))
            .ok_or(RuntimeError::ContextCompactionUnavailable)?;
        self.persist_manual_compaction_summary(ManualCompactionSummaryWriteRequest {
            project: input.project,
            run: prepared.source.source_run(),
            attempt: prepared.source.source_attempt(),
            sequence,
            message: summary,
            current_owner: input.owner,
            source_owner: prepared.source.source_attempt_owner(),
            expected_source: prepared.source.transcript_snapshot().clone(),
        })
        .await?;

        let source_attempt_owner = prepared.source.source_attempt_owner();
        self.store_call(move |store| {
            store.record_usage(CommandId::new(), usage, source_attempt_owner.seat)
        })
        .await?;
        Ok(covered_message_count)
    }

    async fn prepare_manual_compaction(
        &self,
        input: &CompactContextInput,
    ) -> Result<PreparedManualCompaction, RuntimeError> {
        let source = self.capture_compaction_source(input).await?;
        let mut history = Vec::new();
        for chat_source in source.chat_history_sources() {
            let artifact_root = self.inner.artifact_root.clone();
            let project = input.project;
            let artifact = chat_source.input().clone();
            let task_input = self
                .blocking_call(move || {
                    crate::workflows::read_work_execution_input(&artifact_root, project, &artifact)
                })
                .await?;
            history.extend(task_input.messages);
            history.extend(
                self.load_transcript_records(chat_source.transcripts().to_vec())
                    .await?,
            );
        }
        if history.is_empty() {
            history = self
                .load_transcript_records(source.transcript_records().to_vec())
                .await?;
        }
        let hook_calls = crate::hook_runtime::hook_audit_call_ids(&history);
        let history = history
            .into_iter()
            .filter(|message| message.role() != hull_core::Role::System)
            .filter(|message| !crate::prompt_context::is_instruction_warning(message))
            .filter(|message| !crate::hook_runtime::is_hook_audit_message(message, &hook_calls))
            .collect::<Vec<_>>();
        if history.is_empty() {
            return Err(RuntimeError::ContextCompactionUnavailable);
        }

        let (route, adapter) = self.compaction_route(&input.route)?;
        let limits = CompactionLimits::for_model(&route.model, input.max_output_tokens);
        let older = self
            .older_compaction_prefix(CompactionPrefixInput {
                cancellation: &input.cancellation,
                route: &route,
                adapter: adapter.clone(),
                history,
                limits,
                effort: input.effort,
            })
            .await?;
        Ok(PreparedManualCompaction {
            route,
            adapter,
            source,
            older,
            limits,
        })
    }

    async fn capture_compaction_source(
        &self,
        input: &CompactContextInput,
    ) -> Result<ManualContextCheckpointSourceSnapshot, RuntimeError> {
        let project = input.project;
        let seat = input.seat;
        let owner = input.owner;
        let now = hull_core::Timestamp::from_utc(chrono::Utc::now());
        self.store_call(move |store| {
            store.manual_context_checkpoint_source(project, seat, owner, now)
        })
        .await
    }

    async fn prepare_manual_compaction_usage(
        &self,
        project: ProjectId,
        seat: SeatId,
        source: &ManualContextCheckpointSourceSnapshot,
        route: &crate::Route,
        tokens: Option<TokenUsage>,
    ) -> Result<UsageRecord, RuntimeError> {
        let run = source.source_run();
        let scope = self
            .store_call(move |store| {
                store
                    .run_record(project, run)?
                    .map(|record| record.context.scope)
                    .ok_or(hull_store::StoreError::RunNotFound)
            })
            .await?;
        let mut usage =
            manual_compaction_usage(run, source.source_attempt(), scope, seat, route, tokens);
        usage
            .route
            .provider
            .clone_from(&source.source_attempt_route().provider);
        usage
            .route
            .model
            .clone_from(&source.source_attempt_route().model);
        Ok(usage)
    }

    async fn older_compaction_prefix(
        &self,
        input: CompactionPrefixInput<'_>,
    ) -> Result<Vec<Message>, RuntimeError> {
        let (older, _) = split_for_compaction(
            SplitRequest {
                count: CountRequest {
                    adapter: input.adapter,
                    route: input.route.clone(),
                    messages: Vec::new(),
                    tools: Vec::new(),
                    max_output_tokens: Some(
                        input.limits.summary_output.min(input.limits.max_output),
                    ),
                    effort: input.effort,
                },
                protected_context: Vec::new(),
                history: input.history.clone(),
                prompt_history: input.history,
                recent_token_target: input.limits.recent_target,
            },
            input.cancellation.clone(),
        )
        .await?
        .ok_or(RuntimeError::ContextCompactionUnavailable)?;
        if older.is_empty() {
            return Err(RuntimeError::ContextCompactionUnavailable);
        }
        Ok(older)
    }

    fn compaction_route(
        &self,
        route_id: &RouteId,
    ) -> Result<(crate::Route, Arc<dyn Provider>), RuntimeError> {
        let (route, provider) = self.route_provider_snapshot(route_id)?;
        if !route.available_capabilities.contains(Capability::Streaming)
            || !route
                .available_capabilities
                .supports(&route.required_capabilities)
        {
            return Err(RuntimeError::UnsupportedCapability);
        }
        let adapter = provider.adapter.clone();
        let capabilities = adapter.capabilities(&route);
        if !capabilities.contains(Capability::Streaming)
            || !capabilities.supports(&route.required_capabilities)
        {
            return Err(RuntimeError::UnsupportedCapability);
        }
        Ok((route, adapter))
    }
}

fn manual_compaction_usage(
    run: RunId,
    attempt: AttemptId,
    scope: Scope,
    seat: SeatId,
    route: &crate::Route,
    tokens: Option<TokenUsage>,
) -> UsageRecord {
    UsageRecord {
        report_key: format!("manual-compaction-{}", CommandId::new()),
        run,
        attempt,
        scope,
        seat,
        route: UsageRoute {
            provider: route.provider.as_str().to_owned(),
            model: route.model.clone(),
            price_catalog_revision: Some(crate::PRICE_CATALOG_REVISION.to_owned()),
        },
        tokens,
        cost: tokens.and_then(|usage| {
            crate::calculate_usage_cost(route.provider.as_str(), &route.model, usage)
        }),
        status: if tokens.is_some() {
            UsageStatus::ProviderReported
        } else {
            UsageStatus::Unknown
        },
        terminal_reason: TerminalReason::Completed,
    }
}

fn ensure_not_cancelled(cancellation: &CancellationToken) -> Result<(), RuntimeError> {
    if cancellation.is_cancelled() {
        Err(RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled,
        ))
    } else {
        Ok(())
    }
}
