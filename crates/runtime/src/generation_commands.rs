use super::{Runtime, RuntimeError, ToolDispatchMode};
use crate::generation_payload;
use hull_core::{CommandId, Message, RunId, Scope, SeatId, TaskId};
use hull_providers::{ProviderEffort, RouteId};
use hull_store::{CommitReceipt, WakeGenerateAdmission};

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
        self.generate(
            CommandId::new(),
            run,
            Some((scope, task)),
            owner,
            RouteId::from("seat-model-selection"),
            messages,
            max_output_tokens,
            effort,
            None,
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

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(super) async fn generate(
        &self,
        command_id: CommandId,
        run: RunId,
        work: Option<(Scope, TaskId)>,
        owner: SeatId,
        route_id: RouteId,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
        route_plan: Option<Vec<RouteId>>,
        wake_admission: Option<WakeGenerateAdmission>,
        tool_dispatch: ToolDispatchMode,
        rewrite_pin: Option<super::UserModelRewriteDispatchPin>,
        route_registry: Option<super::RouteRegistry>,
        use_seat_model_selection: bool,
        seat_model_admission: Option<hull_store::SeatModelAdmission>,
        persist_user_turn: bool,
    ) -> Result<CommitReceipt, RuntimeError> {
        let input = generation_payload::GenerateInnerInput {
            command_id,
            run,
            work,
            owner,
            route_id,
            messages,
            max_output_tokens,
            effort,
            decision_retry: None,
            retry_interrupted: false,
            route_plan,
            wake_admission,
            tool_dispatch,
            rewrite_pin,
            route_registry,
            use_seat_model_selection,
            seat_model_admission,
            persist_user_turn,
        };
        self.track_generation_input(input).await
    }

    pub(crate) async fn track_generation_input(
        &self,
        input: generation_payload::GenerateInnerInput,
    ) -> Result<CommitReceipt, RuntimeError> {
        let run = input.run;
        let runtime = self.clone();
        self.tracked_future(async move {
            let result = runtime.generate_inner(input).await;
            runtime.inner.shell_tasks.finish_run(run).await;
            result
        })
        .await?
    }

    pub(super) async fn generate_for_seat_message(
        &self,
        input: crate::DeliverSeatMessageInput,
        use_seat_model_selection: bool,
    ) -> Result<(), RuntimeError> {
        let execution = input.execution;
        self.generate(
            input.command_id,
            execution.run,
            execution.work,
            input.seat,
            execution.route,
            vec![input.message],
            execution.max_output_tokens,
            None,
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
