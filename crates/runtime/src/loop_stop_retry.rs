use crate::{Runtime, RuntimeError, ToolDispatchMode, generation_payload};
use hull_core::{CommandId, DecisionId, Message, ProjectId, RunState, RunTarget, Scope};
use hull_providers::{ProviderEffort, RouteId};
use hull_store::StoreError;

pub use hull_store::InterruptedRunDecisionLink;

/// Explicit retry of one observed loop stop. Retain this pin and command/attempt IDs on retry.
#[derive(Clone, Debug)]
pub struct RetryStoppedDecision {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub pin: InterruptedRunDecisionLink,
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

    /// Retries the pinned stop through the ordinary generation lifecycle.
    ///
    /// Admission checks the pin atomically, so an old decision cannot retry a later stop.
    /// # Errors
    /// Returns an invalid transition for a stale pin or an existing generation/admission error.
    /// No decision is acknowledged by this method.
    pub async fn retry_stopped_decision(
        &self,
        request: RetryStoppedDecision,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let input = self.prepare_decision_retry(request).await?;
        let run = input.run;
        let result = Box::pin(self.generate_inner(input)).await;
        self.inner.shell_tasks.finish_run(run).await;
        result.map(|_| ())
    }

    async fn prepare_decision_retry(
        &self,
        request: RetryStoppedDecision,
    ) -> Result<generation_payload::GenerateInnerInput, RuntimeError> {
        let project = request.project;
        let run = request.pin.run;
        let prior_attempt = request.pin.attempt;
        let record = self
            .store_call(move |store| store.run_record(project, run))
            .await?
            .ok_or(StoreError::InvalidTransition)?;
        if record.state != RunState::Interrupted || record.attempt != prior_attempt {
            return Err(StoreError::InvalidTransition.into());
        }
        let route_id = RouteId::from(record.route_id.as_str());
        let RunTarget::Project { task, .. } = record.context.target else {
            return Err(StoreError::InvalidTransition.into());
        };
        let context = record.context;
        // A retry runs on the route settings in force now, not the ones the run started with.
        let route_source = match self
            .route_registry_snapshot()?
            .host_settings
            .and_then(|settings| settings.route_source)
        {
            Some(source) => source,
            None => crate::generation_commands::seat_selection_placeholder_route()?.1,
        };
        Ok(generation_payload::GenerateInnerInput {
            command_id: request.command_id,
            run,
            task: Some(task),
            scope: Some(Scope::of_project(request.project)),
            owner: context.owner,
            route_id,
            route_source,
            messages: request.messages,
            portable_instruction_source: None,
            max_output_tokens: request.max_output_tokens,
            effort: request.effort,
            retry_interrupted: true,
            decision_retry: Some(request.pin),
            route_plan: None,
            wake_admission: None,
            tool_dispatch: ToolDispatchMode::Enabled,
            rewrite_pin: None,
            route_registry: None,
            use_seat_model_selection: false,
            seat_model_admission: None,
            persist_user_turn: false,
        })
    }
}
