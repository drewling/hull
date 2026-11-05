use super::{HeldSeatMessage, RuntimeProjectData, SeatMessageResult, StartedRun, message_blocks};
use hull_core::{
    Actor, AttemptId, CommandId, ContentBlock, Generation, HeldDeliveryId, HeldDeliveryRecord,
    HeldDeliveryRetirementReason, Message, MessageId, Role, RunId, SeatId, ViewAvailability,
};
use hull_runtime::{
    DeliverSeatMessageInput, RetireHeldDeliveryInput, SeatMessageDelivery, SeatMessageExecution,
    SubmitHeldDeliveryInput,
};
use tokio::sync::oneshot;

#[derive(Clone)]
pub(crate) struct HeldDeliveryReview {
    pub record: HeldDeliveryRecord,
    pub text: Option<String>,
}

impl RuntimeProjectData {
    pub(crate) async fn held_delivery_review(
        &self,
        seat: SeatId,
    ) -> Result<Vec<HeldDeliveryReview>, String> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let mut cursor = None;
                let mut items = Vec::new();
                loop {
                    let page = runtime
                        .held_delivery_page(project, seat, cursor, 50)
                        .await
                        .map_err(|error| {
                            format!("Waiting messages could not be loaded: {error}")
                        })?;
                    cursor = page.next_cursor;
                    for record in page.records {
                        let text = match runtime
                            .held_delivery_message(project, seat, record.id)
                            .await
                        {
                            Ok(message) => Some(
                                message
                                    .content()
                                    .iter()
                                    .filter_map(|block| match block {
                                        ContentBlock::Text { text } => Some(text.as_str()),
                                        _ => None,
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n\n"),
                            ),
                            Err(error) => {
                                tracing::warn!(%error, delivery = %record.id, "failed to read held delivery content");
                                None
                            }
                        };
                        items.push(HeldDeliveryReview { record, text });
                    }
                    if cursor.is_none() {
                        break;
                    }
                }
                Ok(items)
            })
            .await
            .map_err(|_| "Hull stopped before waiting messages could be loaded.".to_owned())?
    }

    pub(crate) async fn discard_held_delivery(
        &self,
        record: HeldDeliveryRecord,
    ) -> Result<(), String> {
        if record.project != self.project {
            return Err("That waiting message belongs to a different project.".to_owned());
        }
        let runtime = self.runtime.clone();
        let input = RetireHeldDeliveryInput {
            command_id: CommandId::new(),
            project: record.project,
            seat: record.seat,
            delivery: record.id,
            expected_revision: record.revision,
            actor: Actor::User,
            reason: HeldDeliveryRetirementReason::UserDiscarded,
        };
        self.executor
            .spawn(async move {
                runtime
                    .retire_held_delivery(input)
                    .await
                    .map(|_| ())
                    .map_err(|error| format!("The waiting message could not be discarded: {error}"))
            })
            .await
            .map_err(|_| "Hull stopped before the waiting message could be discarded.".to_owned())?
    }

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
        let generation = generation_precondition(&seat.generation)?;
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
            .map_err(|_| "Hull stopped before the message could be prepared.".to_owned())?
            .map_err(|_| "The seat task could not be loaded. Refresh and try again.".to_owned())?;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "Hull is shutting down. Reopen the project to send a message.".to_owned()
        })?;
        let attempt = AttemptId::new();
        let tool_activity = self.runtime.prepare_tool_activity(run, attempt).ok();
        let provisional = self.runtime.subscribe_provisional();
        let execution = SeatMessageExecution {
            run,
            attempt,
            task: task_id,
            scope: work.scope,
            route: route.route,
            route_source: route.route_source,
            max_output_tokens: None,
        };
        let runtime = self.runtime.clone();
        let submit_command = CommandId::new();
        let input = DeliverSeatMessageInput {
            command_id: CommandId::new(),
            delivery: HeldDeliveryId::new(),
            project,
            seat: seat.seat,
            expected_generation: generation,
            expected_control_revision,
            message: Message::new(
                MessageId::new(),
                Role::User,
                message_blocks(instruction, text),
            ),
            execution: execution.clone(),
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
        match delivery {
            SeatMessageDelivery::Held { record, .. } => {
                Ok(SeatMessageResult::HeldForSeat(HeldSeatMessage {
                    delivery: record.id,
                    revision: record.revision,
                    seat: record.seat,
                    expected_generation: record.original_generation,
                    submit_command,
                    execution,
                }))
            }
            SeatMessageDelivery::Submitted { run, receipt, .. } => {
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
    }

    pub(crate) async fn submit_held_seat_message(
        &self,
        held: HeldSeatMessage,
    ) -> Result<StartedRun, String> {
        let project = self.project;
        let runtime = self.runtime.clone();
        let snapshot = self
            .executor
            .spawn(async move {
                runtime
                    .seat_view_snapshot(project, super::PROJECT_SEAT_LIMIT)
                    .await
            })
            .await
            .map_err(|_| "Hull stopped before the seat could be checked.".to_owned())?
            .map_err(|_| {
                "The seat control state could not be loaded. Refresh and try again.".to_owned()
            })?;
        if !matches!(snapshot.availability, ViewAvailability::Available(())) {
            return Err("Project seats could not be confirmed. Refresh and try again.".to_owned());
        }
        let seat = snapshot
            .seats
            .iter()
            .find(|seat| seat.project == project && seat.seat == held.seat)
            .ok_or_else(|| {
                "The selected seat is no longer available. Refresh and try again.".to_owned()
            })?;
        let ViewAvailability::Available(expected_control_revision) = seat.delivery.control_revision
        else {
            return Err("Seat control state is unavailable. Refresh and try again.".to_owned());
        };
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "Hull is shutting down. Reopen the project to send this message.".to_owned()
        })?;
        let execution = held.execution;
        let run = execution.run;
        let attempt = execution.attempt;
        let task = execution.task;
        let tool_activity = self.runtime.prepare_tool_activity(run, attempt).ok();
        let provisional = self.runtime.subscribe_provisional();
        let input = SubmitHeldDeliveryInput {
            command_id: held.submit_command,
            delivery: held.delivery,
            seat: held.seat,
            expected_delivery_revision: held.revision,
            expected_generation: held.expected_generation,
            expected_control_revision,
            actor: Actor::User,
            run,
            attempt,
            task,
            scope: execution.scope,
            route: execution.route,
            route_source: execution.route_source,
            max_output_tokens: execution.max_output_tokens,
        };
        let runtime = self.runtime.clone();
        let receipt = self
            .executor
            .spawn(async move {
                let _guard = guard;
                runtime.submit_held_delivery(input).await
            })
            .await
            .map_err(|_| "Hull stopped before the message was submitted.".to_owned())?
            .map_err(|error| format!("The message could not be sent: {error}"))?;
        let (completion_tx, completion) = oneshot::channel();
        let _ = completion_tx.send(Ok(receipt));
        Ok(StartedRun {
            project,
            task,
            owner: held.seat,
            run,
            attempt,
            tool_activity,
            provisional,
            completion,
        })
    }
}

pub(super) fn generation_precondition(
    generation: &ViewAvailability<Option<Generation>>,
) -> Result<Option<Generation>, String> {
    match generation {
        ViewAvailability::Available(generation) => Ok(*generation),
        _ => Err("Seat generation is unavailable. Refresh and try again.".to_owned()),
    }
}
