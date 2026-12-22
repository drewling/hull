//! Automatic compaction summaries. One is started before the context fills so the agent keeps
//! working while it is written, and it is swapped in at a later step boundary.

use crate::{
    Runtime, RuntimeError,
    context_compaction::{
        CompactionLimits, CountRequest, SplitRequest, SummaryRequest, covered_summary_projection,
        covered_through, split_for_compaction,
    },
    hook_runtime::AutomaticCompactionHooks,
    provider_usage::ResponseSource,
};
use hull_core::{AttemptId, Message, MessageId, ProjectId, RunContext, Scope, SeatId};
use std::collections::HashSet;
use tokio_util::sync::CancellationToken;

/// The seat a summary belongs to; `None` is Hull chat.
pub(crate) type SummarySeat = (Option<ProjectId>, SeatId);

/// `None` when there is nothing to summarize.
type SummaryResult = Result<Option<Message>, RuntimeError>;

/// A summary being written, or written and not yet used. It lives only in memory and may outlast
/// the run that started it. Dropping it cancels the work.
pub(crate) struct PendingSummary {
    cancellation: CancellationToken,
    pub(crate) task: tokio::task::JoinHandle<SummaryResult>,
    /// The newest summary in the history this one was written from.
    base: Option<MessageId>,
}

impl Drop for PendingSummary {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

/// The share of the compaction target at which a summary is started ahead of need.
pub(super) fn early_target(target: u32) -> u32 {
    target / 20 * 17
}

pub(super) struct SummaryStart<'a> {
    pub(super) context: &'a RunContext,
    pub(super) attempt: AttemptId,
    pub(super) history: &'a [Message],
    /// Messages in `history` that the chat does not hold.
    pub(super) unsaved: HashSet<MessageId>,
    /// What every request carries beside the history.
    pub(super) fixed_context: Vec<Message>,
    /// The messages the seat is working on.
    pub(super) request: Vec<Message>,
    /// The request being sent, without its messages.
    pub(super) count: CountRequest,
    pub(super) limits: CompactionLimits,
    pub(super) target: u32,
    pub(super) provider: String,
    pub(super) scope: Option<Scope>,
    pub(super) cancellation: &'a CancellationToken,
}

struct SummaryJob {
    split: SplitRequest,
    unsaved: HashSet<MessageId>,
    run: hull_core::RunId,
    attempt: AttemptId,
    seat: SummarySeat,
    request: Vec<Message>,
    limits: CompactionLimits,
    what_to_keep: Option<String>,
    provider: String,
    scope: Option<Scope>,
}

impl PendingSummary {
    /// Waits for the summary. Cancelling `run` cancels it.
    pub(super) async fn wait(mut self, run: &CancellationToken) -> SummaryResult {
        let started = std::time::Instant::now();
        let result = tokio::select! {
            biased;
            () = run.cancelled() => Err(hull_providers::ProviderError::Cancelled.into()),
            result = &mut self.task => result
                .unwrap_or_else(|error| Err(RuntimeError::StoreWorkerFailedCause(error))),
        };
        tracing::info!(name: "hull.timing.compaction_wait_finished",
            stage = "compaction_wait",
            elapsed_ms = started.elapsed().as_millis(),
            "the run waited for a compaction summary"
        );
        result
    }
}

fn newest_summary(history: &[Message]) -> Option<MessageId> {
    history
        .iter()
        .rev()
        .find(|message| message.covered_up_to().is_some())
        .map(Message::id)
}

async fn write_summary(
    runtime: Runtime,
    job: SummaryJob,
    cancellation: CancellationToken,
) -> SummaryResult {
    let SummaryJob {
        split,
        unsaved,
        run,
        attempt,
        seat,
        request,
        limits,
        what_to_keep,
        provider,
        scope,
    } = job;
    let (adapter, route, effort) = (
        split.count.adapter.clone(),
        split.count.route.clone(),
        split.count.effort.clone(),
    );
    let model = route.model.clone();
    let started = std::time::Instant::now();
    let (older, _) = split_for_compaction(split, cancellation.clone()).await?;
    tracing::info!(name: "hull.timing.compaction_split_finished",
        stage = "compaction_split",
        elapsed_ms = started.elapsed().as_millis(),
        "found where to split the chat"
    );
    let Some(covered) = covered_through(&older, &unsaved) else {
        return Ok(None);
    };
    let started = std::time::Instant::now();
    let result = runtime
        .summarize_history_prefix(SummaryRequest {
            run,
            attempt,
            route,
            adapter,
            older,
            request,
            limits,
            effort,
            what_to_keep,
            cancellation,
            dispatch_context: seat,
        })
        .await;
    tracing::info!(name: "hull.timing.compaction_summary_finished",
        stage = "compaction_summary",
        elapsed_ms = started.elapsed().as_millis(),
        success = result.is_ok(),
        "compaction summary request finished"
    );
    let (result, usage) = match result {
        Ok((message, usage)) => (Ok(Some(message.with_covered_up_to(covered))), usage),
        Err(failure) => (Err(failure.error), failure.usage),
    };
    if usage.is_some() || result.is_ok() {
        runtime
            .record_response_usage(
                ResponseSource {
                    run,
                    attempt,
                    seat: seat.1,
                    scope,
                    provider: &provider,
                    model: &model,
                },
                usage,
            )
            .await;
    }
    result
}

impl Runtime {
    /// Runs the PreCompact hooks, then finds the split and writes the summary on its own task.
    pub(super) async fn start_summary(
        &self,
        hooks: &mut AutomaticCompactionHooks,
        start: SummaryStart<'_>,
    ) -> Result<PendingSummary, RuntimeError> {
        let history = covered_summary_projection(start.history).into_owned();
        // The oldest message changes only when a summary replaces it, so hooks run once for each.
        let what_to_keep = hooks
            .prepare(
                self,
                start.context,
                start.attempt,
                &history[..history.len().min(1)],
                start.cancellation.clone(),
            )
            .await?;
        let job = SummaryJob {
            unsaved: start.unsaved,
            run: start.context.run,
            attempt: start.attempt,
            seat: (start.context.project(), start.context.owner),
            request: start.request,
            limits: start.limits,
            what_to_keep,
            provider: start.provider,
            scope: start.scope,
            split: SplitRequest {
                count: start.count,
                protected_context: start.fixed_context,
                history,
                recent_token_target: start.limits.recent_target,
                max_tokens: start.target.saturating_sub(start.limits.summary_output),
                force_prefix: true,
            },
        };
        let cancellation = CancellationToken::new();
        Ok(PendingSummary {
            task: tokio::spawn(write_summary(self.clone(), job, cancellation.clone())),
            cancellation,
            base: newest_summary(start.history),
        })
    }

    /// Saves a summary into the run's transcript, keeping the messages that arrived since it was
    /// started. `false` leaves the chat as it was.
    pub(super) async fn save_summary(
        &self,
        run: hull_core::RunId,
        attempt: AttemptId,
        seat: SeatId,
        summary: Message,
        history: &mut Vec<Message>,
    ) -> Result<bool, RuntimeError> {
        let covered = summary.covered_up_to();
        if !history
            .iter()
            .any(|message| Some(message.id()) == covered || message.covered_up_to() == covered)
        {
            return Ok(false);
        }
        match self.persist_transcript(run, attempt, summary.clone()).await {
            Ok(()) => {}
            Err(RuntimeError::ArtifactWrite | RuntimeError::ArtifactWriteCause(_)) => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
        // The compacted request's first event then clears the live meter.
        self.invalidate_context_usage(seat);
        history.push(summary);
        Ok(true)
    }

    fn pending_summaries(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<SummarySeat, PendingSummary>> {
        self.inner
            .pending_summaries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn keep_pending_summary(&self, seat: SummarySeat, pending: PendingSummary) {
        self.pending_summaries().insert(seat, pending);
    }

    pub(super) fn has_pending_summary(&self, seat: SummarySeat) -> bool {
        self.pending_summaries().contains_key(&seat)
    }

    /// Takes the seat's pending summary if it still fits `history`: another summary saved since,
    /// or a chat that no longer holds what it covers, makes it useless. With `finished_only`, one
    /// still being written stays.
    pub(super) fn take_pending_summary(
        &self,
        seat: SummarySeat,
        history: &[Message],
        finished_only: bool,
    ) -> Option<PendingSummary> {
        let mut pending = self.pending_summaries();
        let summary = pending.get(&seat)?;
        if summary.base != newest_summary(history) {
            pending.remove(&seat);
            return None;
        }
        if finished_only && !summary.task.is_finished() {
            return None;
        }
        pending.remove(&seat)
    }

    /// Cancels the seat's pending summary, on Stop or before a manual compaction replaces it.
    pub(crate) fn discard_pending_summary(&self, seat: SummarySeat) {
        self.pending_summaries().remove(&seat);
    }

    /// Cancels every pending summary and waits, so none is still writing when the Store closes.
    pub(crate) async fn stop_pending_summaries(&self) {
        let pending = std::mem::take(&mut *self.pending_summaries());
        for (_, mut summary) in pending {
            summary.cancellation.cancel();
            if let Err(error) = (&mut summary.task).await {
                tracing::warn!(%error, "compaction summary task failed");
            }
        }
    }
}
