use super::{Runtime, RuntimeError, ToolDispatchMode};
use crate::generation_payload;
use hull_core::{
    CommandId, ContentHash, Message, ProjectRelativePath, RunId, Scope, SeatId, SourceRevision,
    TaskId,
};
use hull_providers::{ProviderEffort, RouteId};
use hull_store::{CommitReceipt, WakeGenerateAdmission};

/// An inert route pin for admission that resolves the route from the seat's saved selection.
///
/// This project-relative placeholder gives the common payload hash a stable identity before route
/// resolution. Admission replaces it with the exact host-local provider-routes snapshot and it is
/// never persisted as route provenance.
pub(crate) fn seat_selection_placeholder_route() -> Result<(RouteId, SourceRevision), RuntimeError>
{
    let source_path = ProjectRelativePath::new("hull-cli/provider-routes.json")
        .map_err(|_| RuntimeError::SeatModelRouteUnavailable)?;
    Ok((
        RouteId::from("seat-model-selection"),
        SourceRevision::new(
            source_path,
            ContentHash::sha256(b"pending route resolution"),
        ),
    ))
}

impl Runtime {
    /// Generates a fresh turn using the seat's saved route selection, applying any pending target
    /// atomically with Store admission.
    ///
    /// # Errors
    /// Returns an error if the selected route cannot be resolved, request preparation fails, or
    /// Store rejects the generation admission.
    #[allow(clippy::too_many_arguments)]
    pub async fn generate_with_seat_model_selection(
        &self,
        run: RunId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
    ) -> Result<(), RuntimeError> {
        let (route, route_source) = seat_selection_placeholder_route()?;
        self.generate_operation(
            CommandId::new(),
            run,
            Some((scope, task)),
            owner,
            route,
            route_source,
            messages,
            max_output_tokens,
            effort,
            None,
            ToolDispatchMode::Enabled,
            None,
            None,
            true,
            None,
            false,
        )
        .await
        .map(|_| ())
    }

    /// Generates a work turn using an explicitly selected route and its source revision.
    ///
    /// # Errors
    /// Returns an error if admission, provider execution, or finalization fails.
    pub async fn generate(
        &self,
        command_id: CommandId,
        owner: SeatId,
        execution: crate::SeatMessageExecution,
        messages: Vec<Message>,
        effort: Option<ProviderEffort>,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let work = execution
            .work
            .ok_or(RuntimeError::InvalidWorkExecutionInput)?;
        self.generate_operation(
            command_id,
            execution.run,
            Some(work),
            owner,
            execution.route,
            execution.route_source,
            messages,
            execution.max_output_tokens,
            effort,
            None,
            ToolDispatchMode::Enabled,
            None,
            None,
            false,
            None,
            false,
        )
        .await?;
        self.inner.routine_scheduler_changed.notify_one();
        Ok(())
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(super) async fn generate_operation(
        &self,
        command_id: CommandId,
        run: RunId,
        work: Option<(Scope, TaskId)>,
        owner: SeatId,
        route_id: RouteId,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
        wake_admission: Option<WakeGenerateAdmission>,
        tool_dispatch: ToolDispatchMode,
        rewrite_pin: Option<super::UserModelRewriteDispatchPin>,
        route_registry: Option<super::RouteRegistry>,
        use_seat_model_selection: bool,
        seat_model_admission: Option<hull_store::SeatModelAdmission>,
        persist_user_turn: bool,
    ) -> Result<CommitReceipt, RuntimeError> {
        let result = Box::pin(self.generate_inner(generation_payload::GenerateInnerInput {
            command_id,
            run,
            work,
            owner,
            route_id,
            route_source,
            messages,
            portable_instruction_source: None,
            max_output_tokens,
            effort,
            decision_retry: None,
            retry_interrupted: false,
            wake_admission,
            tool_dispatch,
            rewrite_pin,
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
    ) -> Result<(), RuntimeError> {
        let execution = input.execution;
        self.generate_operation(
            input.command_id,
            execution.run,
            execution.work,
            input.seat,
            execution.route,
            execution.route_source,
            vec![input.message],
            execution.max_output_tokens,
            None,
            None,
            ToolDispatchMode::Enabled,
            None,
            None,
            use_seat_model_selection,
            None,
            true,
        )
        .await
        .map(|_| ())
    }
}
