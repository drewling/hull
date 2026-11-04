use super::{RuntimeProjectData, SeatMessageResult, StartedRun, message_blocks};
use hull_core::{
    AttemptId, CommandId, HeldDeliveryId, Message, MessageId, Role, RunId, ViewAvailability,
};
use hull_runtime::{DeliverSeatMessageInput, SeatMessageDelivery, SeatMessageExecution};
use tokio::sync::oneshot;

impl RuntimeProjectData {
    pub(super) async fn send_seat_message_with_instruction_inner(
        &self,
        seat: hull_core::SeatView,
        text: String,
        instruction: Option<String>,
        run: RunId,
    ) -> Result<SeatMessageResult, String> {
        let text = text.trim().to_owned();
        if text.is_empty() || seat.project != self.project {
            return Err("Write a message for the selected seat.".to_owned());
        }
        if let Some(query) = hull_runtime::commands::parse_saved_compact_query(&text)
            .map_err(|error| error.to_string())?
        {
            let notice = self.saved_compact_notice(seat, query.after).await?;
            return Ok(SeatMessageResult::LocalNotice(notice));
        }
        if let Some(command) = hull_runtime::commands::parse_compact_retry_command(&text)
            .map_err(|error| error.to_string())?
        {
            self.retry_compact_seat_context(seat, command).await?;
            return Ok(SeatMessageResult::Compacted);
        }
        if let Some(compact) = hull_runtime::commands::parse_compact_command(&text)
            .map_err(|error| error.to_string())?
        {
            self.compact_seat_context(seat, compact).await?;
            return Ok(SeatMessageResult::Compacted);
        }
        if !matches!(&seat.current_task, ViewAvailability::Available(Some(_))) {
            return self.start_seat_work(seat, text, instruction, run).await;
        }

        self.send_active_task_message(seat, text, instruction, run)
            .await
    }

    async fn send_active_task_message(
        &self,
        seat: hull_core::SeatView,
        text: String,
        instruction: Option<String>,
        run: RunId,
    ) -> Result<SeatMessageResult, String> {
        let ViewAvailability::Available(Some(task)) = seat.current_task else {
            return Err("This seat has no current task. Try again after it reloads.".to_owned());
        };
        let ViewAvailability::Available(Some(generation)) = seat.generation else {
            return Err("Seat generation is unavailable. Refresh and try again.".to_owned());
        };
        let ViewAvailability::Available(expected_control_revision) = seat.delivery.control_revision
        else {
            return Err("Seat control state is unavailable. Refresh and try again.".to_owned());
        };
        let context = self.project_runtime_context(self.project).await?;
        let route_settings = if self.project_contexts.is_startup_project(self.project) {
            self.route_settings.clone()
        } else {
            context.route_settings
        };
        let route = Self::resolve_start_route_with_settings(&route_settings)?;
        let runtime = self.runtime.clone();
        let project = self.project;
        let task_id = task.id;
        let work = self
            .executor
            .spawn(async move { runtime.work_snapshot(project, task_id, 100).await })
            .await
            .map_err(|_| "The Runtime stopped before the message could be prepared.".to_owned())?
            .map_err(|_| "The seat task could not be loaded. Refresh and try again.".to_owned())?;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "The Runtime is shutting down. Reopen the project to send a message.".to_owned()
        })?;
        let attempt = AttemptId::new();
        let tool_activity = self.runtime.prepare_tool_activity(run, attempt).ok();
        let provisional = self.runtime.subscribe_provisional();
        let runtime = self.runtime.clone();
        let input = DeliverSeatMessageInput {
            command_id: CommandId::new(),
            delivery: HeldDeliveryId::new(),
            project,
            seat: seat.seat,
            expected_generation: Some(generation),
            expected_control_revision,
            message: Message::new(
                MessageId::new(),
                Role::User,
                message_blocks(instruction, text),
            ),
            execution: SeatMessageExecution {
                run,
                attempt,
                task: task_id,
                scope: work.scope,
                route: route.route,
                route_source: route.route_source,
                max_output_tokens: None,
            },
        };
        let delivery = self
            .executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .deliver_seat_message_with_seat_model_selection(input)
                    .await
            })
            .await
            .map_err(|_| "The Runtime stopped before the message was submitted.".to_owned())?
            .map_err(|error| format!("The message could not be sent: {error}"))?;
        let SeatMessageDelivery::Submitted { run, receipt, .. } = delivery else {
            return Ok(SeatMessageResult::Held);
        };
        let (completion_tx, completion) = oneshot::channel();
        let _ = completion_tx.send(Ok(receipt));
        Ok(SeatMessageResult::Started(StartedRun {
            project,
            task: task_id,
            owner: seat.seat,
            run,
            attempt,
            tool_activity,
            provisional,
            completion,
        }))
    }
}
