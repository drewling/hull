//! Explicit, user-requested compaction over a completed seat transcript.

use crate::{
    Runtime, RuntimeError,
    context_compaction::{
        CHECKPOINT_FORMAT_VERSION, CompactionLimits, CountRequest, NewCheckpointInput,
        SUMMARY_PROMPT_VERSION, SplitRequest, SummaryCheckpoint, SummaryRequest,
        split_for_compaction,
    },
};
use hull_core::{
    ArtifactRef, AttemptId, CommandId, ContentHash, Message, OwnerFence, ProjectId,
    ProjectRelativePath, RunId, Scope, SeatId, TerminalReason, Timestamp, TokenUsage, UsageRecord,
    UsageRoute, UsageStatus,
};
use hull_providers::{Capability, Provider, ProviderEffort, RouteId};
use hull_store::{
    AdmitManualContextCheckpointInput, ManualContextCheckpointIntent,
    ManualContextCheckpointReceipt, ManualContextCheckpointRequest,
    ManualContextCheckpointRequestInput, ManualContextCheckpointSourceSnapshot,
    ManualContextCheckpointTranscriptSummary,
};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Inputs for one explicit compaction command. Reuse `command_id` when retrying the same command.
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

enum ManualCompactionPreparation {
    Replay(Box<ManualContextCheckpointReceipt>),
    Ready(Box<PreparedManualCompaction>),
}

struct PreparedManualCompaction {
    route: crate::Route,
    adapter: Arc<dyn Provider>,
    source: ManualContextCheckpointSourceSnapshot,
    older: Vec<Message>,
    limits: CompactionLimits,
    request: ManualContextCheckpointRequest,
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
    /// Summarizes a completed transcript prefix and durably admits the checkpoint.
    ///
    /// The caller must retain and reuse the command ID when retrying the same user command.
    /// A receipt replay does not call the provider again, but the absence of a receipt does not
    /// establish that a prior provider call was never dispatched. Retrying without a receipt can
    /// therefore call the provider again.
    ///
    /// # Errors
    /// Returns an error if the seat is active or controlled, its source or checkpoint lineage
    /// changes, the provider cannot summarize the selected history, cancellation is requested,
    /// or durable artifact admission fails.
    pub async fn compact_context(
        &self,
        input: CompactContextInput,
    ) -> Result<ManualContextCheckpointReceipt, RuntimeError> {
        let _runtime_operation = self.begin_public_operation()?;
        self.reconcile_project_startup(input.project, crate::DEFAULT_STARTUP_RECOVERY_LIMIT)
            .await?;
        match self.prepare_manual_compaction(&input).await? {
            ManualCompactionPreparation::Replay(receipt) => Ok(*receipt),
            ManualCompactionPreparation::Ready(prepared) => {
                self.compact_context_under_operation(input, *prepared).await
            }
        }
    }

    async fn compact_context_under_operation(
        &self,
        input: CompactContextInput,
        prepared: PreparedManualCompaction,
    ) -> Result<ManualContextCheckpointReceipt, RuntimeError> {
        ensure_not_cancelled(&input.cancellation)?;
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
        let covered_through = prepared
            .request
            .covered_through
            .ok_or(RuntimeError::ContextCompactionUnavailable)?;
        let summary = summary.with_covered_up_to(covered_through);
        let checkpoint = SummaryCheckpoint::new(NewCheckpointInput {
            project: input.project,
            seat: input.seat,
            source_run: prepared.source.source_run(),
            source_attempt: prepared.source.source_attempt(),
            source_high_water: prepared.source.transcript_snapshot().high_water,
            source_transcript_fingerprint: prepared
                .source
                .transcript_snapshot()
                .fingerprint
                .clone(),
            owner_generation: input.owner.generation,
            source_prefix: &prepared.older,
            parent_checkpoint_hash: prepared.request.expected_parent.clone(),
            model: prepared.route.model,
            summary,
            summary_usage,
        })?;
        let bytes =
            serde_json::to_vec(&checkpoint).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let checkpoint_hash = ContentHash::sha256(&bytes);
        let relative = checkpoint_path(input.project, input.seat, &checkpoint_hash)?;
        let artifact_root = self.inner.artifact_root.clone();
        let identity = self
            .blocking_call({
                let relative = relative.clone();
                move || crate::write_private_artifact_beneath(&artifact_root, &relative, &bytes)
            })
            .await?;
        let transcript_summary = self
            .write_manual_summary_transcript(input.project, &prepared.source, &checkpoint.summary)
            .await?;
        ensure_not_cancelled(&input.cancellation)?;

        let admission = AdmitManualContextCheckpointInput {
            request: prepared.request,
            checkpoint_hash: checkpoint_hash.clone(),
        };
        let verify_root = self.inner.artifact_root.clone();
        let verify_relative = relative;
        let receipt = self
            .store_call_with_runtime_error(move |store| {
                crate::verify_private_artifact_beneath(
                    &verify_root,
                    &verify_relative,
                    &checkpoint_hash,
                    identity,
                )?;
                store
                    .admit_manual_context_checkpoint_with_summary(admission, transcript_summary)
                    .map_err(RuntimeError::Store)
            })
            .await?;
        let source_attempt_owner = prepared.source.source_attempt_owner();
        self.store_call(move |store| {
            store.record_usage(CommandId::new(), usage, source_attempt_owner)
        })
        .await?;
        Ok(receipt)
    }

    async fn write_manual_summary_transcript(
        &self,
        project: ProjectId,
        source: &hull_store::ManualContextCheckpointSourceSnapshot,
        summary: &Message,
    ) -> Result<ManualContextCheckpointTranscriptSummary, RuntimeError> {
        let sequence = source
            .transcript_snapshot()
            .high_water
            .map_or(Some(0), |high_water| high_water.checked_add(1))
            .ok_or(RuntimeError::ContextCompactionUnavailable)?;
        let bytes =
            serde_json::to_vec(summary).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let content_hash = ContentHash::sha256(&bytes);
        let path = ProjectRelativePath::new(format!(
            "{project}/transcripts/{}-{}-{sequence}-{content_hash}.json",
            source.source_run(),
            source.source_attempt()
        ))
        .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let artifact = ArtifactRef {
            path: path.clone(),
            content_hash,
            media_type: Some("application/json".to_owned()),
        };
        let artifact_root = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            crate::write_artifact(&artifact_root.join(path.as_str()), &bytes)
        })
        .await?;
        Ok(ManualContextCheckpointTranscriptSummary {
            command_id: CommandId::new(),
            artifact,
            sequence,
        })
    }

    async fn prepare_manual_compaction_usage(
        &self,
        project: ProjectId,
        seat: SeatId,
        source: &hull_store::ManualContextCheckpointSourceSnapshot,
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

    async fn prepare_manual_compaction(
        &self,
        input: &CompactContextInput,
    ) -> Result<ManualCompactionPreparation, RuntimeError> {
        ensure_not_cancelled(&input.cancellation)?;
        let intent = manual_intent(input)?;
        if let Some(receipt) = self
            .store_call({
                let intent = intent.clone();
                move |store| store.lookup_manual_context_checkpoint_receipt(&intent)
            })
            .await?
        {
            return Ok(ManualCompactionPreparation::Replay(Box::new(receipt)));
        }
        let (route, adapter) = self.compaction_route(&input.route)?;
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
        let (expected_revision, expected_parent) =
            self.checkpoint_tip(input.project, input.seat).await?;
        let request = ManualContextCheckpointRequest::from_source_snapshot(
            &source,
            ManualContextCheckpointRequestInput {
                intent,
                owner: input.owner,
                expected_revision,
                expected_parent,
                covered_message_count: u64::try_from(older.len())
                    .map_err(|_| RuntimeError::ContextCompactionUnavailable)?,
                covered_through: older.last().map(Message::id),
                source_prefix_hash: hash_messages(&older)?,
                format_version: CHECKPOINT_FORMAT_VERSION,
                summary_version: SUMMARY_PROMPT_VERSION,
                now: Timestamp::from_utc(chrono::Utc::now()),
            },
        )
        .map_err(RuntimeError::Store)?;
        if let Some(receipt) = self
            .store_call({
                let request = request.clone();
                move |store| store.preflight_manual_context_checkpoint(&request)
            })
            .await?
        {
            return Ok(ManualCompactionPreparation::Replay(Box::new(receipt)));
        }
        Ok(ManualCompactionPreparation::Ready(Box::new(
            PreparedManualCompaction {
                route,
                adapter,
                source,
                older,
                limits,
                request,
            },
        )))
    }

    async fn capture_compaction_source(
        &self,
        input: &CompactContextInput,
    ) -> Result<ManualContextCheckpointSourceSnapshot, RuntimeError> {
        let project = input.project;
        let seat = input.seat;
        let owner = input.owner;
        let now = Timestamp::from_utc(chrono::Utc::now());
        self.store_call(move |store| {
            store.manual_context_checkpoint_source(project, seat, owner, now)
        })
        .await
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

    async fn checkpoint_tip(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<(u64, Option<ContentHash>), RuntimeError> {
        let revision = self
            .store_call(move |store| store.context_checkpoint_revision(project, seat))
            .await?;
        let run_admissions = self
            .store_call(move |store| store.context_checkpoint_admissions(project, seat))
            .await?;
        let manual_admissions = self
            .store_call(move |store| store.manual_context_checkpoint_admissions(project, seat))
            .await?;
        let parent = run_admissions
            .iter()
            .map(|admission| (admission.revision, admission.checkpoint_hash.clone()))
            .chain(
                manual_admissions
                    .iter()
                    .map(|admission| (admission.revision, admission.checkpoint_hash.clone())),
            )
            .max_by_key(|(revision, _)| *revision)
            .map(|(_, hash)| hash);
        Ok((revision, parent))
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

fn manual_intent(
    input: &CompactContextInput,
) -> Result<ManualContextCheckpointIntent, RuntimeError> {
    let stable_request_fingerprint = ContentHash::sha256(
        &serde_json::to_vec(&(
            input.what_to_keep.as_deref(),
            input.route.as_str(),
            input.effort,
            input.max_output_tokens,
        ))
        .map_err(|_| RuntimeError::CommandPayloadEncoding)?,
    );
    Ok(ManualContextCheckpointIntent {
        command_id: input.command_id,
        project: input.project,
        seat: input.seat,
        stable_request_fingerprint,
    })
}

fn checkpoint_path(
    project: ProjectId,
    seat: SeatId,
    content_hash: &ContentHash,
) -> Result<ProjectRelativePath, RuntimeError> {
    ProjectRelativePath::new(format!(
        "seats/{project}/{seat}/continuity/{content_hash}.json"
    ))
    .map_err(|_| RuntimeError::ArtifactWrite)
}

fn hash_messages(messages: &[Message]) -> Result<ContentHash, RuntimeError> {
    serde_json::to_vec(messages)
        .map(|bytes| ContentHash::sha256(&bytes))
        .map_err(|_| RuntimeError::CommandPayloadEncoding)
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
