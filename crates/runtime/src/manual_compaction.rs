//! Explicit, user-requested compaction over a completed seat transcript.

use crate::{
    Runtime, RuntimeError,
    context_compaction::{
        CompactionLimits, CountRequest, SplitRequest, SummaryRequest, covered_through,
        split_for_compaction,
    },
    provider_usage::ResponseSource,
};
use hull_core::{AttemptId, Message, ProjectId, RunId, Scope, SeatId};
use hull_providers::{Provider, ProviderEffort, RouteId};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Inputs for one explicit compaction command.
#[derive(Clone, Debug)]
pub struct CompactContextInput {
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
                request: Vec::new(),
                limits: prepared.limits,
                effort: input.effort,
                what_to_keep: input.what_to_keep,
                cancellation: input.cancellation.clone(),
                dispatch_context: (Some(input.project), input.seat),
            })
            .await
            .map_err(|failure| failure.error)?;
        ensure_not_cancelled(&input.cancellation)?;

        let covered_message_count = prepared.older.len();
        let covered_through =
            covered_through(&prepared.older).ok_or(RuntimeError::ContextCompactionUnavailable)?;
        let summary = summary.with_covered_up_to(covered_through);
        self.persist_transcript(prepared.target.run, prepared.target.attempt, summary)
            .await?;

        self.record_response_usage(
            ResponseSource {
                run: prepared.target.run,
                attempt: prepared.target.attempt,
                seat: input.seat,
                scope: Some(Scope::of_project(input.project)),
                provider: prepared.route.provider.as_str(),
                model: &prepared.target.model,
            },
            summary_usage,
        )
        .await;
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
        // As a turn sends it, so an earlier summary goes into the new one.
        let mut history = self
            .load_generation_chat_history(Some(project), seat)
            .await?;
        if history.is_empty() {
            let run = target.run;
            let records = self
                .store_call(move |store| store.context_transcripts(seat, run))
                .await?;
            history = Self::chat_history_messages(vec![(None, records)]);
        }
        if history.is_empty() {
            return Err(RuntimeError::ContextCompactionUnavailable);
        }

        let (route, adapter) = self.compaction_route(&input.route)?;
        let limits = CompactionLimits::new(
            self.route_model_limits(&route).await,
            input.max_output_tokens,
        );
        let older = self
            .older_compaction_prefix(CompactionPrefixInput {
                cancellation: &input.cancellation,
                route: &route,
                adapter: adapter.clone(),
                history,
                limits,
                effort: input.effort.clone(),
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
        mut input: CompactionPrefixInput<'_>,
    ) -> Result<Vec<Message>, RuntimeError> {
        let images = self.load_history_attachments(&mut input.history).await?;
        self.project_request_attachments(input.route, &mut input.history)
            .await;
        let images = self
            .load_request_attachments(
                &*input.adapter,
                input.route,
                &mut input.history,
                &images,
                |_| false,
            )
            .await?;
        let (older, _) = split_for_compaction(
            SplitRequest {
                count: CountRequest {
                    adapter: input.adapter,
                    route: input.route.clone(),
                    messages: Vec::new(),
                    tools: Arc::default(),
                    max_output_tokens: Some(input.limits.summary_output),
                    effort: input.effort,
                    images,
                },
                protected_context: Vec::new(),
                history: input.history,
                recent_token_target: input.limits.recent_target,
                max_tokens: input.limits.kept_limit(),
            },
            input.cancellation.clone(),
        )
        .await?;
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

fn ensure_not_cancelled(cancellation: &CancellationToken) -> Result<(), RuntimeError> {
    if cancellation.is_cancelled() {
        Err(RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled,
        ))
    } else {
        Ok(())
    }
}
