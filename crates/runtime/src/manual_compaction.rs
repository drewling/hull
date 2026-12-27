//! Explicit, user-requested compaction over a finished seat transcript.

use crate::{
    Runtime, RuntimeError,
    context_compaction::{
        CompactionLimits, RequestParts, SplitRequest, SummaryRequest, covered_through,
        split_for_compaction,
    },
    provider_usage::ResponseSource,
    request_images::KeepAttachments,
};
use hull_core::{AttemptId, Message, ProjectId, RunId, Scope, SeatId};
use hull_providers::{Provider, ProviderEffort, RouteId};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Inputs for one explicit compaction command.
#[derive(Clone, Debug)]
pub struct CompactContextInput {
    pub project: Option<ProjectId>,
    pub seat: SeatId,
    /// `None` runs on the seat's own model, effort and speed.
    pub route: Option<RouteId>,
    pub what_to_keep: Option<String>,
    pub effort: Option<ProviderEffort>,
    pub max_output_tokens: Option<u32>,
    pub cancellation: CancellationToken,
}

/// The origin of a currently running compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionKind {
    Manual,
    Automatic,
}

/// A running compaction. Only a manual one has its own cancellation; an automatic one stops
/// with its run.
pub(crate) enum CompactionEntry {
    Manual(CancellationToken),
    Automatic,
}

impl CompactionEntry {
    fn kind(&self) -> CompactionKind {
        match self {
            Self::Manual(_) => CompactionKind::Manual,
            Self::Automatic => CompactionKind::Automatic,
        }
    }
}

pub(crate) struct CompactionGuard {
    runtime: Runtime,
    change: crate::RunChange,
    entry: Arc<CompactionEntry>,
}

impl Drop for CompactionGuard {
    fn drop(&mut self) {
        let seat = self.change.owner;
        let mut entries = self
            .runtime
            .inner
            .compactions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if entries
            .get(&seat)
            .is_some_and(|entry| Arc::ptr_eq(entry, &self.entry))
        {
            entries.remove(&seat);
            drop(entries);
            drop(
                self.runtime
                    .inner
                    .changes
                    .send(crate::RuntimeChange::Run(self.change)),
            );
            // Work that waited while the seat looked busy can start now.
            self.runtime
                .inner
                .notify_queued_seat_messages((self.change.project, seat));
            self.runtime.inner.routine_scheduler_changed.owe_reply();
        }
    }
}

impl Runtime {
    /// Returns the current compaction for a seat, if any.
    pub fn compaction(&self, seat: SeatId) -> Option<CompactionKind> {
        self.inner
            .compactions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&seat)
            .map(|entry| entry.kind())
    }

    /// Requests cancellation of the seat's manual compaction.
    pub fn cancel_compaction(&self, seat: SeatId) -> bool {
        let entries = self
            .inner
            .compactions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(CompactionEntry::Manual(cancellation)) =
            entries.get(&seat).map(|entry| &**entry)
        {
            cancellation.cancel();
            true
        } else {
            false
        }
    }

    /// Marks the seat as compacting `run`'s context. While a manual compaction runs, the seat
    /// looks busy, so new work waits for it.
    pub(crate) fn begin_compaction(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        run: RunId,
        entry: CompactionEntry,
    ) -> Result<CompactionGuard, RuntimeError> {
        let mut entries = self
            .inner
            .compactions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if entries.contains_key(&seat) {
            return Err(RuntimeError::ContextCompactionUnavailable);
        }
        if matches!(entry, CompactionEntry::Manual(_))
            && self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .values()
                .any(|run| run.owner == seat)
        {
            return Err(RuntimeError::ContextCompactionUnavailable);
        }
        let entry = Arc::new(entry);
        entries.insert(seat, entry.clone());
        drop(entries);
        // Only this seat's views reread, to show or hide the compaction status.
        let change = crate::RunChange {
            project,
            owner: seat,
            run,
            state: None,
        };
        drop(self.inner.changes.send(crate::RuntimeChange::Run(change)));
        Ok(CompactionGuard {
            runtime: self.clone(),
            change,
            entry,
        })
    }
}

struct CompactionTarget {
    run: RunId,
    attempt: AttemptId,
}

struct PreparedManualCompaction {
    route: crate::Route,
    adapter: Arc<dyn Provider>,
    target: CompactionTarget,
    older: Vec<Message>,
    limits: CompactionLimits,
    effort: Option<ProviderEffort>,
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
        let (project, seat) = (input.project, input.seat);
        let record = self
            .store_call(move |store| store.manual_compaction_target(project, seat))
            .await?;
        let _compaction = self.begin_compaction(
            project,
            seat,
            record.context.run,
            CompactionEntry::Manual(input.cancellation.clone()),
        )?;
        self.discard_pending_summary((project, seat));

        let prepared = self.prepare_manual_compaction(&input, &record).await?;
        let (summary, summary_usage) = self
            .summarize_history_prefix(SummaryRequest {
                run: prepared.target.run,
                attempt: prepared.target.attempt,
                route: prepared.route.clone(),
                adapter: prepared.adapter,
                older: prepared.older.clone(),
                request: Vec::new(),
                limits: prepared.limits,
                effort: prepared.effort,
                what_to_keep: input.what_to_keep,
                cancellation: input.cancellation.clone(),
                dispatch_context: (input.project, input.seat),
            })
            .await
            .map_err(|failure| failure.error)?;
        ensure_not_cancelled(&input.cancellation)?;

        let covered_message_count = prepared.older.len();
        let covered_through = covered_through(&prepared.older, &Default::default())
            .ok_or(RuntimeError::ContextCompactionUnavailable)?;
        let summary = summary.with_covered_up_to(covered_through);
        self.persist_transcript(prepared.target.run, prepared.target.attempt, summary)
            .await?;
        self.invalidate_context_usage(input.seat);

        self.record_response_usage(
            ResponseSource {
                run: prepared.target.run,
                attempt: prepared.target.attempt,
                seat: input.seat,
                scope: input.project.map(Scope::of_project),
                provider: prepared.route.provider.as_str(),
                model: &prepared.route.model,
            },
            summary_usage,
        )
        .await;
        Ok(covered_message_count)
    }

    async fn prepare_manual_compaction(
        &self,
        input: &CompactContextInput,
        record: &hull_core::RunRecord,
    ) -> Result<PreparedManualCompaction, RuntimeError> {
        let (project, seat) = (input.project, input.seat);
        let target = CompactionTarget {
            run: record.context.run,
            attempt: record.attempt,
        };
        // As a turn sends it, so an earlier summary goes into the new one.
        let mut history = self.load_generation_chat_history(project, seat).await?;
        if history.is_empty() {
            let run = target.run;
            let records = self
                .store_call(move |store| store.context_transcripts(seat, run))
                .await?;
            history = Self::chat_history_messages(vec![(None, records, false)]);
            history
                .iter_mut()
                .for_each(Message::clear_provider_reasoning);
        }
        if history.is_empty() {
            return Err(RuntimeError::ContextCompactionUnavailable);
        }

        let registry = self.route_registry_snapshot()?;
        let chosen = match &input.route {
            Some(_) => None,
            None => Some(self.resolve_seat_route(&registry, project, seat).await?),
        };
        let route_id = input.route.clone().unwrap_or_else(|| {
            RouteId::from(
                chosen
                    .as_ref()
                    .map_or_default(|chosen| chosen.account.as_str()),
            )
        });
        let defaults = crate::generation_setup::request_settings(
            &registry,
            &route_id,
            &crate::ProviderRequestDefaults {
                effort: input.effort.clone(),
                max_output_tokens: input.max_output_tokens,
            },
        );
        let model = chosen.as_ref().map(|chosen| chosen.model.as_str());
        let (mut route, adapter) = self.compaction_route(&route_id, model)?;
        let effort = match &chosen {
            Some(chosen) if input.effort.is_none() => chosen.effort.clone(),
            _ => defaults.effort,
        };
        route.service_tier = chosen.and_then(|chosen| chosen.speed);
        let limits = self
            .compaction_limits(&route, &*adapter, defaults.max_output_tokens)
            .await;
        let older = self
            .older_compaction_prefix(CompactionPrefixInput {
                cancellation: &input.cancellation,
                route: &route,
                adapter: adapter.clone(),
                history,
                limits,
                effort: effort.clone(),
            })
            .await?;
        Ok(PreparedManualCompaction {
            route,
            adapter,
            target,
            older,
            limits,
            effort,
        })
    }

    async fn older_compaction_prefix(
        &self,
        mut input: CompactionPrefixInput<'_>,
    ) -> Result<Vec<Message>, RuntimeError> {
        self.leave_out_missing_attachments(&mut input.history)
            .await?;
        let images = self
            .load_request_attachments(
                &*input.adapter,
                input.route,
                &mut input.history,
                &mut Vec::new(),
                KeepAttachments::None,
            )
            .await?;
        let (older, _) = split_for_compaction(SplitRequest {
            parts: RequestParts {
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
            force_prefix: false,
        });
        ensure_not_cancelled(input.cancellation)?;
        if older.is_empty() {
            return Err(RuntimeError::NothingToCompact);
        }
        Ok(older)
    }

    fn compaction_route(
        &self,
        route_id: &RouteId,
        model: Option<&str>,
    ) -> Result<(crate::Route, Arc<dyn Provider>), RuntimeError> {
        let (route, provider) = self.route_provider_snapshot(route_id, model)?;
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
