use super::{RuntimeProjectData, SeatMessageResult, StartedRun, message_blocks};
use hull_core::{AttemptId, CommandId, Message, MessageId, Role, RunId, ViewAvailability};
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
        if hull_runtime::commands::parse_clear_command(&text)
            .map_err(|error| error.to_string())?
        {
            self.clear_seat_transcript_context(seat).await?;
            return Ok(SeatMessageResult::Cleared);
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
            .map_err(|_| "Hull stopped before the message could be prepared.".to_owned())?
            .map_err(|_| "The seat task could not be loaded. Refresh and try again.".to_owned())?;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "Hull is shutting down. Reopen the project to send a message.".to_owned()
        })?;
        let attempt = AttemptId::new();
        let tool_activity = self.runtime.prepare_tool_activity(run, attempt).ok();
        let provisional = self.runtime.subscribe_provisional();
        let runtime = self.runtime.clone();
        let input = DeliverSeatMessageInput {
            command_id: CommandId::new(),
            project,
            seat: seat.seat,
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
            .map_err(|_| "Hull stopped before the message was submitted.".to_owned())?
            .map_err(|error| format!("The message could not be sent: {error}"))?;
        let (run, attempt, completion) = match delivery {
            SeatMessageDelivery::Submitted { run, .. } => {
                let (completion_tx, completion) = oneshot::channel();
                let _ = completion_tx.send(Ok(()));
                (run, attempt, completion)
            }
            SeatMessageDelivery::Queued {
                started,
                completion: queued_completion,
                ..
            } => {
                let (completion_tx, completion) = oneshot::channel();
                tokio::spawn(async move {
                    if let Ok(result) = queued_completion.await {
                        let _ = completion_tx.send(result);
                    }
                });
                let (run, attempt) = match started
                    .await
                    .map_err(|_| "The queued message stopped before it could start.".to_owned())?
                    .map_err(|error| format!("The queued message could not start: {error}"))?
                {
                    hull_runtime::QueuedSeatMessageStart::Started(admitted) => {
                        (admitted.run, admitted.attempt)
                    }
                };
                (run, attempt, completion)
            }
        };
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
