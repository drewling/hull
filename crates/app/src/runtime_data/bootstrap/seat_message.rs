use super::{RuntimeProjectData, SeatMessageResult, StartedRun, message_blocks};
use hull_core::{AttemptId, CommandId, Message, MessageId, Role, RunId, ViewError};
use hull_runtime::{DeliverSeatMessageInput, SeatMessageDelivery, SeatMessageExecution};
use tokio::sync::oneshot;

impl RuntimeProjectData {
    pub(super) async fn send_seat_message_with_instruction_inner(
        &self,
        seat: hull_core::SeatView,
        text: String,
        message: Message,
        run: RunId,
    ) -> Result<SeatMessageResult, String> {
        let text = text.trim().to_owned();
        if text.is_empty() || seat.project != self.project {
            return Err("Write a message for the selected seat.".to_owned());
        }
        if hull_runtime::commands::parse_clear_command(&text).map_err(|error| error.to_string())? {
            self.clear_seat_transcript_context(seat).await?;
            return Ok(SeatMessageResult::Cleared);
        }
        if let Some(compact) = hull_runtime::commands::parse_compact_command(&text) {
            self.compact_seat_context(seat, compact).await?;
            return Ok(SeatMessageResult::Compacted);
        }
        if !matches!(&seat.current_task, Ok(Some(_))) {
            return self.start_seat_work(seat, text, message, run).await;
        }

        self.send_active_task_message(seat, message, run).await
    }

    async fn send_active_task_message(
        &self,
        seat: hull_core::SeatView,
        message: Message,
        run: RunId,
    ) -> Result<SeatMessageResult, String> {
        let Ok(Some(task)) = seat.current_task else {
            return Err("This seat has no current task. Try again after it reloads.".to_owned());
        };
        self.project_runtime_context(self.project).await?;
        let route = super::RuntimeModelData::new(self.host_data(), Some(self.project))
            .resolve_seat_route(seat.seat)
            .await?;
        let runtime = self.runtime.clone();
        let project = self.project;
        let task_id = task.id;
        let work = self
            .executor
            .spawn(async move { runtime.work_snapshot(project, task_id, 100).await })
            .await
            .map_err(|_| "Hull stopped before the message could be prepared.".to_owned())?
            .map_err(|_| "The seat task could not be loaded. Refresh and try again.".to_owned())?;
        let input = DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: seat.seat,
            message,
            execution: SeatMessageExecution {
                run,
                work: Some((work.scope, task_id)),
                route: route.route,
                max_output_tokens: None,
            },
        };
        self.host_data().dispatch_seat_message(input).await
    }
}

impl super::RuntimeHostData {
    pub(crate) async fn send_seat_message(
        &self,
        target: crate::seat_view::SeatViewTarget,
        project_seat: Option<(RuntimeProjectData, hull_core::SeatView)>,
        text: String,
        run: RunId,
    ) -> Result<SeatMessageResult, String> {
        match (target.project, project_seat) {
            (Some(project), Some((data, seat)))
                if target.seat != self.hull_seat_id()
                    && data.project() == project
                    && seat.project == project
                    && seat.seat == target.seat =>
            {
                data.send_seat_message(seat, text, run).await
            }
            (None, None) if target.seat == self.hull_seat_id() => {
                let text = text.trim().to_owned();
                if text.is_empty() {
                    return Err("Write a message for Hull.".to_owned());
                }
                let route = super::RuntimeModelData::new(self.clone(), None)
                    .resolve_seat_route(target.seat)
                    .await?;
                self.dispatch_seat_message(DeliverSeatMessageInput {
                    command_id: CommandId::new(),
                    seat: target.seat,
                    message: Message::new(MessageId::new(), Role::User, message_blocks(None, text)),
                    execution: SeatMessageExecution {
                        run,
                        work: None,
                        route: route.route,
                        max_output_tokens: None,
                    },
                })
                .await
            }
            _ => Err("This chat no longer matches the selected seat.".to_owned()),
        }
    }

    pub(crate) async fn seat_run_state(
        &self,
        target: crate::seat_view::SeatViewTarget,
    ) -> Result<Option<hull_runtime::RunAdmitted>, ViewError> {
        let runtime = self.runtime.clone();
        match self
            .executor
            .spawn(async move {
                let Some((run, hull_core::RunState::Running)) =
                    runtime.seat_run_state(target.project, target.seat).await?
                else {
                    return Ok(None);
                };
                let record = runtime
                    .run_record(target.project, run)
                    .await?
                    .ok_or(hull_runtime::RuntimeError::StoreWorkerFailed)?;
                Ok::<_, hull_runtime::RuntimeError>(Some(hull_runtime::RunAdmitted {
                    project: target.project,
                    task: record.context.task(),
                    run,
                    attempt: record.attempt,
                    owner: target.seat,
                }))
            })
            .await
        {
            Ok(Ok(state)) => Ok(state),
            _ => Err(ViewError::Unknown),
        }
    }

    async fn dispatch_seat_message(
        &self,
        input: DeliverSeatMessageInput,
    ) -> Result<SeatMessageResult, String> {
        let cancellation = tokio_util::sync::CancellationToken::new();
        let guard = self
            .tracker
            .begin_cancellable_operation(cancellation.clone())
            .ok_or_else(|| "Hull is shutting down. Reopen Hull to send a message.".to_owned())?;
        let project = input.execution.work.map(|(scope, _)| scope.project());
        let task = input.execution.work.map(|(_, task)| task);
        let owner = input.seat;
        let run = input.execution.run;
        let tool_activity = self
            .runtime
            .prepare_tool_activity(run)
            .inspect_err(|error| tracing::warn!(%error, "Could not prepare seat tool activity"))
            .ok();
        let provisional = self.runtime.subscribe_provisional();
        let mut cancellation_admitted = self.runtime.subscribe_run_admitted();
        let runtime = self.runtime.clone();
        let (started_tx, mut started) = oneshot::channel();
        let (completion_tx, mut completion) = oneshot::channel();
        self.executor.spawn(async move {
            let _guard = guard;
            let delivery = async {
                let (started_receipt, run_completion) = match runtime.send_to_seat(input).await {
                    Ok(SeatMessageDelivery::Submitted { started, completion, .. })
                    | Ok(SeatMessageDelivery::Queued { started, completion, .. }) => {
                        (started, completion)
                    }
                    Err(error) => {
                        drop(started_tx.send(Err(error)));
                        return Err(hull_runtime::RuntimeError::StoreWorkerFailed);
                    }
                };
                let admitted = match started_receipt.await {
                    Ok(Ok(admitted)) => admitted,
                    Ok(Err(error)) => {
                        drop(started_tx.send(Err(error)));
                        return Err(hull_runtime::RuntimeError::StoreWorkerFailed);
                    }
                    Err(_) => {
                        drop(started_tx.send(Err(hull_runtime::RuntimeError::StoreWorkerFailed)));
                        return Err(hull_runtime::RuntimeError::StoreWorkerFailed);
                    }
                };
                drop(started_tx.send(Ok(admitted)));
                run_completion
                    .await
                    .map_err(|_| hull_runtime::RuntimeError::StoreWorkerFailed)?
            };
            tokio::pin!(delivery);
            let result = tokio::select! {
                result = &mut delivery => result,
                () = cancellation.cancelled() => {
                    let stopping = async {
                        loop {
                            if runtime.cancel_seat_message(run).await? { return Ok::<_, hull_runtime::RuntimeError>(()); }
                            loop {
                                match cancellation_admitted.recv().await {
                                    Ok(event) if event.run == run => break,
                                    Ok(_) => {},
                                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
                                }
                            }
                        }
                    };
                    tokio::pin!(stopping);
                    tokio::select! {
                        result = &mut delivery => result,
                        stopped = &mut stopping => {
                            if let Err(error) = stopped {
                                tracing::warn!(%error, %run, "Could not stop seat run during shutdown");
                            }
                            delivery.await
                        }
                    }
                }
            };
            // The mounted stream owns the receiver and observes provider or queue failure.
            drop(completion_tx.send(result.map(|()| hull_core::RunState::Completed)));
        });
        loop {
            tokio::select! {
                receipt = &mut started => match receipt {
                    Ok(Ok(event)) if event.project == project && event.task == task && event.owner == owner && event.run == run => {
                        return Ok(SeatMessageResult::Started(StartedRun {
                            project, task, owner, run, attempt: event.attempt, tool_activity, provisional, completion,
                        }));
                    }
                    Ok(Ok(_)) => return Err("Hull stopped before the run could be observed.".to_owned()),
                    Ok(Err(_)) => return Err("Couldn't confirm the message. Check the transcript before sending again.".to_owned()),
                    Err(_) => return Err("Hull stopped before the run could be observed.".to_owned()),
                },
                result = &mut completion => {
                    let result = result.map_err(|_| "Hull stopped before the message could be confirmed.".to_owned())?;
                    let event = match started.try_recv() {
                        Ok(Ok(event)) if event.project == project && event.task == task && event.owner == owner && event.run == run => Some(event),
                        _ => None,
                    };
                    if event.is_none() && result.is_err() {
                        return Err("Couldn't confirm the message. Check the transcript before sending again.".to_owned());
                    }
                    let (sender, completion) = oneshot::channel();
                    drop(sender.send(result));
                    return Ok(SeatMessageResult::Started(StartedRun {
                        project, task, owner, run, attempt: event.map_or(AttemptId::FIRST, |event| event.attempt), tool_activity, provisional, completion,
                    }));
                }
            }
        }
    }
}
