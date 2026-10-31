use crate::{GenerateOutcome, Runtime, RuntimeError, ToolDispatchMode, generation_payload};
use hull_core::{AttemptId, CommandId, ContentHash, DecisionId, Message, ProjectId, RunState};
use hull_providers::{ProviderEffort, RouteId};
use hull_store::{CommitReceipt, GeneratePayloadHashV1, StoreError};

pub use hull_store::InterruptedRunDecisionLink;

/// Explicit retry of one observed loop stop. Retain this pin and command/attempt IDs on retry.
#[derive(Clone, Debug)]
pub struct RetryStoppedDecision {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub pin: InterruptedRunDecisionLink,
    pub attempt: AttemptId,
    pub messages: Vec<Message>,
    pub max_output_tokens: Option<u32>,
    pub effort: Option<ProviderEffort>,
}

impl Runtime {
    /// Returns an exact, currently interrupted run/attempt linked to this stop decision.
    ///
    /// Acknowledging a decision alone does not resume the run. A missing or stale link is `None`.
    /// # Errors
    /// Returns shutdown or Store read errors without inferring a run from the decision ID.
    pub async fn interrupted_run_for_decision(
        &self,
        project: ProjectId,
        decision: DecisionId,
    ) -> Result<Option<InterruptedRunDecisionLink>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.interrupted_run_for_decision(project, decision))
            .await
    }

    /// Retries the pinned stop through the ordinary fenced generation lifecycle.
    ///
    /// An exact successful admission replays before current stop or provider configuration reads.
    /// First admission checks the pin again atomically, so an old decision cannot retry a later stop.
    /// The returned receipt proves admission, not that work completed or the decision was resolved.
    /// # Errors
    /// Returns a payload conflict for changed replay inputs, an invalid transition for a stale pin,
    /// or the existing generation/admission errors. No decision is acknowledged by this method.
    pub async fn retry_stopped_decision(
        &self,
        request: RetryStoppedDecision,
    ) -> Result<CommitReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let bytes = generation_payload::encode_decision_retry(
            request.project,
            &request.pin,
            request.attempt,
            &request.messages,
            request.max_output_tokens,
            request.effort,
        )?;
        let hash = GeneratePayloadHashV1(ContentHash::sha256(&bytes));
        let command = request.command_id;
        let replay_pin = request.pin.clone();
        if let Some(replay) = self
            .store_call(move |store| {
                store.replay_generate_for_decision_with_dispatch_tracking(
                    command,
                    &hash,
                    &replay_pin,
                )
            })
            .await?
        {
            if replay.context.run != request.pin.run
                || replay.attempt != request.attempt
                || replay.context.scope.project() != request.project
            {
                return Err(StoreError::CommandPayloadConflict.into());
            }
            return Ok(replay.receipt);
        }
        let input = self.prepare_decision_retry(request).await?;
        let run = input.run;
        let result = Box::pin(self.generate_inner(input)).await;
        self.inner.shell_tasks.finish_run(run).await;
        match result? {
            GenerateOutcome::Submitted(receipt) => Ok(receipt),
            GenerateOutcome::Held { .. } => Err(StoreError::InvalidTransition.into()),
        }
    }

    async fn prepare_decision_retry(
        &self,
        request: RetryStoppedDecision,
    ) -> Result<generation_payload::GenerateInnerInput, RuntimeError> {
        let project = request.project;
        let run = request.pin.run;
        let prior_attempt = request.pin.attempt;
        let snapshot = self
            .store_call(move |store| store.generation_retry_snapshot(project, run, prior_attempt))
            .await?;
        let record = snapshot.run.ok_or(StoreError::InvalidTransition)?;
        let prior = snapshot
            .latest_attempt
            .ok_or(StoreError::InvalidTransition)?;
        if record.state != RunState::Interrupted || prior.attempt != prior_attempt {
            return Err(StoreError::InvalidTransition.into());
        }
        let context = record.context;
        Ok(generation_payload::GenerateInnerInput {
            command_id: request.command_id,
            run,
            attempt: request.attempt,
            task: context.task,
            scope: context.scope,
            owner: context.owner.seat,
            route_id: RouteId::from(prior.route.route.as_str()),
            route_source: prior.route.source_revision,
            messages: request.messages,
            portable_instruction_source: None,
            max_output_tokens: request.max_output_tokens,
            effort: request.effort,
            retry_interrupted: true,
            safe_blocked_resume: false,
            decision_retry: Some(request.pin),
            route_plan: None,
            held_submission: None,
            wake_admission: None,
            tool_dispatch: ToolDispatchMode::Enabled,
            rewrite_pin: None,
            seat_message: None,
            operation: None,
            route_registry: None,
            use_seat_model_selection: false,
            seat_model_admission: None,
        })
    }
}
