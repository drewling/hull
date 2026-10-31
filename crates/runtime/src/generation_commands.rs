use super::{GenerateOutcome, Runtime, RuntimeError, StoreError, ToolDispatchMode};
use crate::{generation_payload, project_operation::ProjectOperationOwner};
use hull_core::{
    AttemptId, CommandId, ContentHash, Message, ProjectId, ProjectRelativePath, RunId, RunState,
    Scope, SeatId, SourceRevision, TaskId,
};
use hull_providers::{ProviderEffort, RouteId};
use hull_store::{
    CommitReceipt, HeldGenerateAdmission, SeatMessageAdmissionInput, WakeGenerateAdmission,
};

impl Runtime {
    /// Continues a durably blocked run only through Store's atomic safety recheck. Exact command
    /// replays are resolved from the stable caller payload before current recovery state is read.
    ///
    /// # Errors
    /// Returns an error if the blocked run is not safely resumable, its persisted route or
    /// transcript is unavailable, or Store rejects the admission.
    #[allow(clippy::too_many_arguments)]
    pub async fn resume_blocked_run(
        &self,
        command_id: CommandId,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
    ) -> Result<CommitReceipt, RuntimeError> {
        let payload_hash =
            generation_payload::blocked_resume_payload_hash(&messages, max_output_tokens, effort)?;
        let replay = self
            .store_call(move |store| {
                store.replay_blocked_generate(command_id, &payload_hash, run, attempt)
            })
            .await?;
        if let Some(replay) = replay {
            if replay.context.scope.project() != project {
                return Err(StoreError::CommandPayloadConflict.into());
            }
            return Ok(replay.receipt);
        }

        let snapshot = self
            .store_call(move |store| store.generation_retry_snapshot(project, run, attempt))
            .await?;
        let record = snapshot
            .run
            .as_ref()
            .ok_or(RuntimeError::StartupReconciliationRequired)?;
        if snapshot.requested_attempt.is_none()
            && !matches!(record.state, RunState::Interrupted | RunState::Blocked)
        {
            return Err(RuntimeError::StartupReconciliationRequired);
        }
        let prior = snapshot
            .requested_attempt
            .as_ref()
            .or(snapshot.latest_attempt.as_ref())
            .ok_or(RuntimeError::StartupReconciliationRequired)?;
        self.generate_safe_blocked_resume(
            command_id,
            run,
            attempt,
            record.context.task,
            record.context.scope,
            record.context.owner.seat,
            RouteId::from(prior.route.route.as_str()),
            prior.route.source_revision.clone(),
            messages,
            max_output_tokens,
            effort,
        )
        .await
    }

    /// Generates a fresh turn using the seat's saved route selection, applying any pending target
    /// atomically with Store admission. Exact command replay is resolved before route lookup.
    ///
    /// # Errors
    /// Returns an error if the selected route cannot be resolved, request preparation fails, or
    /// Store rejects the generation admission.
    #[allow(clippy::too_many_arguments)]
    pub async fn generate_with_seat_model_selection(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
    ) -> Result<CommitReceipt, RuntimeError> {
        // This inert revision gives the common payload hash a stable command identity before route
        // resolution. Admission replaces it with the exact host-local provider-routes snapshot;
        // this project-relative placeholder is never persisted as route provenance.
        let source_path = ProjectRelativePath::new("hull-cli/provider-routes.json")
            .map_err(|_| RuntimeError::SeatModelRouteUnavailable)?;
        self.generate(
            command_id,
            run,
            attempt,
            task,
            scope,
            owner,
            RouteId::from("seat-model-selection"),
            SourceRevision::new(
                source_path,
                ContentHash::sha256(b"pending route resolution"),
            ),
            messages,
            max_output_tokens,
            effort,
            false,
            None,
            None,
            None,
            ToolDispatchMode::Enabled,
            None,
            None,
            None,
            true,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(super) async fn generate_or_retry_interrupted(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        route: RouteId,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
        tool_dispatch: ToolDispatchMode,
    ) -> Result<CommitReceipt, RuntimeError> {
        let snapshot_project = scope.project();
        let snapshot = self
            .store_call(move |store| {
                store.generation_retry_snapshot(snapshot_project, run, attempt)
            })
            .await?;
        let interrupted = snapshot
            .run
            .as_ref()
            .filter(|record| record.state == RunState::Interrupted);
        let attempt_already_exists = snapshot.requested_attempt.is_some();
        if attempt_already_exists {
            return match self
                .retry_interrupted(
                    command_id,
                    scope.project(),
                    run,
                    attempt,
                    messages.clone(),
                    max_output_tokens,
                    effort,
                )
                .await
            {
                Err(RuntimeError::Store(StoreError::CommandPayloadConflict)) => {
                    self.generate(
                        command_id,
                        run,
                        attempt,
                        task,
                        scope,
                        owner,
                        route,
                        route_source,
                        messages,
                        max_output_tokens,
                        effort,
                        false,
                        None,
                        None,
                        None,
                        tool_dispatch,
                        None,
                        None,
                        None,
                        false,
                        None,
                    )
                    .await
                }
                result => result,
            };
        }
        if let Some(record) = interrupted {
            if tool_dispatch == ToolDispatchMode::Disabled {
                return Err(RuntimeError::StartupReconciliationRequired);
            }
            let context = &record.context;
            let prior_route = snapshot.latest_attempt.as_ref().map(|record| &record.route);
            if context.task != task
                || context.scope != scope
                || context.owner.seat != owner
                || prior_route.is_none_or(|prior| {
                    prior.route != route.as_str() || prior.source_revision != route_source
                })
            {
                return Err(RuntimeError::StartupReconciliationRequired);
            }
            return self
                .retry_interrupted(
                    command_id,
                    scope.project(),
                    run,
                    attempt,
                    messages,
                    max_output_tokens,
                    effort,
                )
                .await;
        }

        self.generate(
            command_id,
            run,
            attempt,
            task,
            scope,
            owner,
            route,
            route_source,
            messages,
            max_output_tokens,
            effort,
            false,
            None,
            None,
            None,
            tool_dispatch,
            None,
            None,
            None,
            false,
            None,
        )
        .await
    }

    pub(super) async fn submit_generate_routes(
        &self,
        command: super::RuntimeCommand,
    ) -> Result<CommitReceipt, RuntimeError> {
        let super::RuntimeCommand::GenerateRoutes {
            command_id,
            run,
            task,
            scope,
            owner,
            routes,
            route_source,
            messages,
            max_output_tokens,
        } = command
        else {
            unreachable!("only GenerateRoutes commands are dispatched here")
        };
        self.generate_routes(
            command_id,
            run,
            task,
            scope,
            owner,
            routes,
            route_source,
            messages,
            max_output_tokens,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn generate_routes(
        &self,
        command_id: CommandId,
        run: RunId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        routes: Vec<(AttemptId, RouteId)>,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
    ) -> Result<CommitReceipt, RuntimeError> {
        // The common generation path performs durable replay before route validation. Empty
        // route plans therefore use inert placeholders that never reach Store or provider setup.
        let (attempt, route_id) = routes
            .first()
            .cloned()
            .unwrap_or_else(|| (AttemptId::new(), RouteId::from("")));
        self.generate(
            command_id,
            run,
            attempt,
            task,
            scope,
            owner,
            route_id,
            route_source,
            messages,
            max_output_tokens,
            None,
            false,
            Some(routes),
            None,
            None,
            ToolDispatchMode::Enabled,
            None,
            None,
            None,
            false,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn retry_interrupted(
        &self,
        command_id: CommandId,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
    ) -> Result<CommitReceipt, RuntimeError> {
        if self.blocked_run_resume_status(run).await?.is_some() {
            return Err(RuntimeError::BlockedRunRequiresSafeResume);
        }
        let snapshot = self
            .store_call(move |store| store.generation_retry_snapshot(project, run, attempt))
            .await?;
        let run_record = snapshot
            .run
            .as_ref()
            .ok_or(RuntimeError::StartupReconciliationRequired)?;
        let context = run_record.context.clone();
        let existing_attempt = snapshot.requested_attempt.as_ref();
        if let Some(existing_attempt) = existing_attempt {
            let route = existing_attempt.route.clone();
            return self
                .generate(
                    command_id,
                    run,
                    attempt,
                    context.task,
                    context.scope,
                    context.owner.seat,
                    RouteId::from(route.route.as_str()),
                    route.source_revision,
                    messages,
                    max_output_tokens,
                    effort,
                    true,
                    None,
                    None,
                    None,
                    ToolDispatchMode::Enabled,
                    None,
                    None,
                    None,
                    false,
                    None,
                )
                .await;
        }
        if run_record.state != RunState::Interrupted {
            return Err(RuntimeError::StartupReconciliationRequired);
        }
        let prior_attempt = snapshot.latest_attempt.as_ref();
        let route = prior_attempt
            .map(|record| record.route.clone())
            .ok_or(RuntimeError::StartupReconciliationRequired)?;
        let route_id = RouteId::from(route.route.as_str());
        self.generate(
            command_id,
            run,
            attempt,
            context.task,
            context.scope,
            context.owner.seat,
            route_id,
            route.source_revision,
            messages,
            max_output_tokens,
            effort,
            true,
            None,
            None,
            None,
            ToolDispatchMode::Enabled,
            None,
            None,
            None,
            false,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(super) async fn generate(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        route_id: RouteId,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
        retry_interrupted: bool,
        route_plan: Option<Vec<(AttemptId, RouteId)>>,
        held_submission: Option<HeldGenerateAdmission>,
        wake_admission: Option<WakeGenerateAdmission>,
        tool_dispatch: ToolDispatchMode,
        rewrite_pin: Option<super::UserModelRewriteDispatchPin>,
        operation: Option<ProjectOperationOwner>,
        route_registry: Option<super::RouteRegistry>,
        use_seat_model_selection: bool,
        seat_model_admission: Option<hull_store::SeatModelAdmission>,
    ) -> Result<CommitReceipt, RuntimeError> {
        let result = Box::pin(self.generate_inner(generation_payload::GenerateInnerInput {
            command_id,
            run,
            attempt,
            task,
            scope,
            owner,
            route_id,
            route_source,
            messages,
            portable_instruction_source: None,
            max_output_tokens,
            effort,
            decision_retry: None,
            retry_interrupted,
            safe_blocked_resume: false,
            route_plan,
            held_submission,
            wake_admission,
            tool_dispatch,
            rewrite_pin,
            seat_message: None,
            operation,
            route_registry,
            use_seat_model_selection,
            seat_model_admission,
        }))
        .await;
        self.inner.shell_tasks.finish_run(run).await;
        match result? {
            GenerateOutcome::Submitted(receipt) => Ok(receipt),
            GenerateOutcome::Held { .. } => Err(StoreError::InvalidTransition.into()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn generate_safe_blocked_resume(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        route_id: RouteId,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
    ) -> Result<CommitReceipt, RuntimeError> {
        let result = Box::pin(self.generate_inner(generation_payload::GenerateInnerInput {
            command_id,
            run,
            attempt,
            task,
            scope,
            owner,
            route_id,
            route_source,
            messages,
            portable_instruction_source: None,
            max_output_tokens,
            effort,
            decision_retry: None,
            retry_interrupted: true,
            safe_blocked_resume: true,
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
        }))
        .await;
        self.inner.shell_tasks.finish_run(run).await;
        match result? {
            GenerateOutcome::Submitted(receipt) => Ok(receipt),
            GenerateOutcome::Held { .. } => Err(StoreError::InvalidTransition.into()),
        }
    }

    pub(super) async fn generate_for_seat_message(
        &self,
        input: crate::DeliverSeatMessageInput,
        seat_message: SeatMessageAdmissionInput,
    ) -> Result<GenerateOutcome, RuntimeError> {
        let execution = input.execution;
        let run = execution.run;
        let result = Box::pin(self.generate_inner(generation_payload::GenerateInnerInput {
            command_id: input.command_id,
            run: execution.run,
            attempt: execution.attempt,
            task: execution.task,
            scope: execution.scope,
            owner: input.seat,
            route_id: execution.route,
            route_source: execution.route_source,
            messages: vec![input.message],
            portable_instruction_source: None,
            max_output_tokens: execution.max_output_tokens,
            effort: None,
            decision_retry: None,
            retry_interrupted: false,
            safe_blocked_resume: false,
            route_plan: None,
            held_submission: None,
            wake_admission: None,
            tool_dispatch: ToolDispatchMode::Enabled,
            rewrite_pin: None,
            seat_message: Some(seat_message),
            operation: None,
            route_registry: None,
            use_seat_model_selection: false,
            seat_model_admission: None,
        }))
        .await;
        self.inner.shell_tasks.finish_run(run).await;
        result
    }
}
