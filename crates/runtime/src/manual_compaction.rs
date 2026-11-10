//! Explicit, user-requested compaction over a completed seat transcript.

use crate::{
    Runtime, RuntimeError,
    context_compaction::{
        CompactionLimits, CountRequest, SplitRequest, SummaryRequest, split_for_compaction,
    },
};
use hull_core::{
    AttemptId, CommandId, Message, ProjectId, RunId, Scope, SeatId, TerminalReason, TokenUsage,
    UsageRecord, UsageRoute, UsageStatus,
};
use hull_providers::{Provider, ProviderEffort, RouteId};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Inputs for one explicit compaction command.
#[derive(Clone, Debug)]
pub struct CompactContextInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub route: RouteId,
    pub what_to_keep: Option<String>,
    pub effort: Option<ProviderEffort>,
    pub max_output_tokens: Option<u32>,
    pub cancellation: CancellationToken,
}

struct CompactionTarget {
    run: RunId,
    attempt: AttemptId,
    model: String,
}

struct PreparedManualCompaction {
    route: crate::Route,
    adapter: Arc<dyn Provider>,
    target: CompactionTarget,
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
        ensure_not_cancelled(&input.cancellation)?;

        let prepared = self.prepare_manual_compaction(&input).await?;
        let (summary, summary_usage) = self
            .summarize_history_prefix(SummaryRequest {
                run: prepared.target.run,
                attempt: prepared.target.attempt,
                route: prepared.route.clone(),
                adapter: prepared.adapter,
                older: prepared.older.clone(),
                limits: prepared.limits,
                effort: input.effort,
                what_to_keep: input.what_to_keep,
                cancellation: input.cancellation.clone(),
                dispatch_context: crate::provider_dispatch::ProviderDispatchContext::Store {
                    project: Some(input.project),
                    owner: input.seat,
                },
            })
            .await
            .map_err(|failure| failure.error)?;
        ensure_not_cancelled(&input.cancellation)?;

        let usage = prepare_manual_compaction_usage(
            input.project,
            input.seat,
            &prepared.target,
            &prepared.route,
            summary_usage,
        );
        let covered_message_count = prepared.older.len();
        let covered_through = prepared
            .older
            .last()
            .map(Message::id)
            .ok_or(RuntimeError::ContextCompactionUnavailable)?;
        let summary = summary.with_covered_up_to(covered_through);
        self.persist_transcript(prepared.target.run, prepared.target.attempt, summary)
            .await?;

        let usage_seat = input.seat;
        self.store_call(move |store| store.record_usage(CommandId::new(), usage, usage_seat))
            .await?;
        Ok(covered_message_count)
    }

    async fn prepare_manual_compaction(
        &self,
        input: &CompactContextInput,
    ) -> Result<PreparedManualCompaction, RuntimeError> {
        let (project, seat) = (input.project, input.seat);
        let record = self
            .store_call(move |store| store.manual_compaction_target(project, seat))
            .await?;
        let target = CompactionTarget {
            run: record.context.run,
            attempt: record.attempt,
            model: record.model,
        };
        let mut entries = self
            .store_call(move |store| store.completed_chat_history(project, seat, None))
            .await?;
        if entries.is_empty() {
            let run = target.run;
            let records = self
                .store_call(move |store| store.context_transcripts(seat, run))
                .await?;
            entries.push((None, records));
        }
        let history = self.chat_history_messages(Some(project), entries).await?;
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
            target,
            older,
            limits,
        })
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
        let adapter = provider.adapter.clone();
        Ok((route, adapter))
    }
}

fn prepare_manual_compaction_usage(
    project: ProjectId,
    seat: SeatId,
    target: &CompactionTarget,
    route: &crate::Route,
    tokens: Option<TokenUsage>,
) -> UsageRecord {
    UsageRecord {
        report_key: format!("manual-compaction-{}", CommandId::new()),
        run: target.run,
        attempt: target.attempt,
        scope: Some(Scope::of_project(project)),
        seat,
        route: UsageRoute {
            provider: route.provider.as_str().to_owned(),
            model: target.model.clone(),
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
