use super::{Runtime, RuntimeError, ToolDispatchMode};
use crate::generation_payload;
use hull_core::{CommandId, Message, RunId, Scope, SeatId, TaskId};
use hull_providers::{ProviderEffort, RouteId};

struct FinalizationNotification {
    sender: tokio::sync::broadcast::Sender<crate::RuntimeChange>,
    change: crate::RunChange,
    finalized: bool,
}

impl Drop for FinalizationNotification {
    fn drop(&mut self) {
        if !self.finalized {
            self.change.state = None;
        }
        // A dropped or panicking caller still invalidates observers without claiming a barrier.
        drop(self.sender.send(crate::RuntimeChange::Run(self.change)));
    }
}

impl Runtime {
    /// Generates a fresh turn using the seat's saved route selection, applying any pending target
    /// atomically with Store admission.
    ///
    /// # Errors
    /// Returns an error if the selected route cannot be resolved, request preparation fails, or
    /// Store rejects the generation admission.
    #[expect(
        clippy::too_many_arguments,
        reason = "The public generation request carries the seat, messages, model selection, and limits."
    )]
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
        let _operation = self.begin_public_operation()?;
        self.generate_operation(generation_payload::GenerateInnerInput {
            command_id: CommandId::new(),
            run,
            work: Some((scope, task)),
            owner,
            route_id: RouteId::from("seat-model-selection"),
            messages,
            max_output_tokens,
            effort,
            wake_admission: None,
            tool_dispatch: ToolDispatchMode::Enabled,
            route_registry: None,
            use_seat_model_selection: true,
            seat_model_admission: None,
            persist_user_turn: false,
            pending_message: None,
        })
        .await
    }

    /// Generates a work turn using an explicitly selected route.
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
        self.generate_operation(generation_payload::GenerateInnerInput {
            command_id,
            run: execution.run,
            work: Some(work),
            owner,
            route_id: execution.route,
            messages,
            max_output_tokens: execution.max_output_tokens,
            effort,
            wake_admission: None,
            tool_dispatch: ToolDispatchMode::Enabled,
            route_registry: None,
            use_seat_model_selection: false,
            seat_model_admission: None,
            persist_user_turn: false,
            pending_message: None,
        })
        .await?;
        self.inner.routine_scheduler_changed.notify_one();
        Ok(())
    }

    pub(super) async fn generate_operation(
        &self,
        input: generation_payload::GenerateInnerInput,
    ) -> Result<(), RuntimeError> {
        let run = input.run;
        let mut notification = FinalizationNotification {
            sender: self.inner.changes.clone(),
            change: crate::RunChange {
                project: input.project(),
                owner: input.owner,
                run,
                state: None,
            },
            finalized: false,
        };
        let result = Box::pin(self.generate_inner(input, &mut notification.change.state)).await;
        self.inner.shell_tasks.finish_run(run).await;
        if notification.change.state.is_some() {
            self.wait_until_run_inactive(run).await?;
        }
        notification.finalized = true;
        result
    }

    pub(super) async fn generate_for_seat_message(
        &self,
        input: crate::DeliverSeatMessageInput,
        use_seat_model_selection: bool,
        pending_message: Option<hull_store::PendingMessage>,
    ) -> Result<(), RuntimeError> {
        let execution = input.execution;
        self.generate_operation(generation_payload::GenerateInnerInput {
            command_id: input.command_id,
            run: execution.run,
            work: execution.work,
            owner: input.seat,
            route_id: execution.route,
            messages: vec![input.message],
            max_output_tokens: execution.max_output_tokens,
            effort: None,
            wake_admission: None,
            tool_dispatch: ToolDispatchMode::Enabled,
            route_registry: None,
            use_seat_model_selection,
            seat_model_admission: None,
            persist_user_turn: true,
            pending_message,
        })
        .await
    }
}
