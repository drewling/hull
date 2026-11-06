use super::{Runtime, RuntimeError, StoreError, ToolDispatchMode};
use crate::generation_payload;
use hull_core::{
    AttemptId, CommandId, ContentHash, Message, ProjectId, ProjectRelativePath, RunId, RunState,
    Scope, SeatId, SourceRevision, TaskId,
};
use hull_providers::{ProviderEffort, RouteId};
use hull_store::{CommitReceipt, WakeGenerateAdmission};

impl Runtime {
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
            ToolDispatchMode::Enabled,
            None,
            None,
            None,
            true,
            None,
            false,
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
                        tool_dispatch,
                        None,
                        None,
                        None,
                        false,
                        None,
                        false,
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
            tool_dispatch,
            None,
            None,
            None,
            false,
            None,
            false,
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
            return Err(RuntimeError::InvalidCommandDispatch);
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
            ToolDispatchMode::Enabled,
            None,
            None,
            None,
            false,
            None,
            false,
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
        let snapshot = self
            .store_call(move |store| store.generation_retry_snapshot(project, run, attempt))
            .await?;
        let run_record = snapshot
            .run
            .as_ref()
            .ok_or(RuntimeError::StartupReconciliationRequired)?;
        let context = run_record.context.clone();
        let route = if let Some(existing_attempt) = snapshot.requested_attempt.as_ref() {
            existing_attempt.route.clone()
        } else if run_record.state == RunState::Interrupted {
            snapshot
                .latest_attempt
                .as_ref()
                .map(|record| record.route.clone())
                .ok_or(RuntimeError::StartupReconciliationRequired)?
        } else {
            return Err(RuntimeError::StartupReconciliationRequired);
        };
        self.generate(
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
            ToolDispatchMode::Enabled,
            None,
            None,
            None,
            false,
            None,
            false,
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
        wake_admission: Option<WakeGenerateAdmission>,
        tool_dispatch: ToolDispatchMode,
        rewrite_pin: Option<super::UserModelRewriteDispatchPin>,
        operation: Option<ProjectId>,
        route_registry: Option<super::RouteRegistry>,
        use_seat_model_selection: bool,
        seat_model_admission: Option<hull_store::SeatModelAdmission>,
        persist_user_turn: bool,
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
            route_plan,
            wake_admission,
            tool_dispatch,
            rewrite_pin,
            operation,
            route_registry,
            use_seat_model_selection,
            seat_model_admission,
            persist_user_turn,
        }))
        .await;
        self.inner.shell_tasks.finish_run(run).await;
        result
    }

    pub(super) async fn generate_for_seat_message(
        &self,
        input: crate::DeliverSeatMessageInput,
        use_seat_model_selection: bool,
    ) -> Result<CommitReceipt, RuntimeError> {
        let execution = input.execution;
        self.generate(
            input.command_id,
            execution.run,
            execution.attempt,
            execution.task,
            execution.scope,
            input.seat,
            execution.route,
            execution.route_source,
            vec![input.message],
            execution.max_output_tokens,
            None,
            false,
            None,
            None,
            ToolDispatchMode::Enabled,
            None,
            None,
            None,
            use_seat_model_selection,
            None,
            true,
        )
        .await
    }
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;
    use crate::RuntimeCommand;
    use hull_core::{CommandId, RunId};

    #[tokio::test]
    async fn generation_dispatch_rejects_a_command_for_another_dispatcher() {
        let root = tempfile::tempdir().expect("scratch directory is available");
        let runtime = crate::tests::test_runtime(root.path());

        let result = runtime
            .submit_generate_routes(RuntimeCommand::Cancel {
                command_id: CommandId::new(),
                run: RunId::new(),
            })
            .await;

        assert!(matches!(result, Err(RuntimeError::InvalidCommandDispatch)));
    }
}
