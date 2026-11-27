use super::{
    RunProvisionalReceiver, RuntimeProjectData, SeatMessageResult, StartedRun, message_blocks,
};
use hull_core::{Message, MessageId, ProjectId, Role, RunId, ViewError};
use hull_runtime::{
    DeliverSeatMessageInput, RuntimeError, RuntimeStoreErrorKind, SeatMessageExecution,
};
use tokio::sync::oneshot;

type StartedSeatMessage =
    Result<(hull_runtime::RunAdmitted, RunProvisionalReceiver), hull_runtime::RuntimeError>;
type SeatMessageCompletion = Result<hull_core::RunState, hull_runtime::RuntimeError>;

impl RuntimeProjectData {
    pub(super) async fn send_seat_message_with_instruction_inner(
        &self,
        seat: hull_core::SeatView,
        text: String,
        message: Message,
        run: RunId,
    ) -> Result<SeatMessageResult, String> {
        let text = text.trim().to_owned();
        let has_attachment = message.content().iter().any(|block| {
            matches!(
                block,
                hull_core::ContentBlock::Image { .. } | hull_core::ContentBlock::File { .. }
            )
        });
        if (text.is_empty() && !has_attachment) || seat.project != self.project {
            return Err("Write a message for the selected seat.".to_owned());
        }
        if !has_attachment
            && hull_runtime::commands::parse_clear_command(&text)
                .map_err(|error| error.to_string())?
        {
            self.clear_seat_transcript_context(seat).await?;
            return Ok(SeatMessageResult::Cleared);
        }
        if !has_attachment
            && let Some(compact) = hull_runtime::commands::parse_compact_command(&text)
        {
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
            seat: seat.seat,
            message,
            execution: SeatMessageExecution {
                run,
                work: Some((work.scope, task_id)),
                route: route.route,
                max_output_tokens: None,
            },
        };
        self.host_data().dispatch_seat_message(input, None).await
    }
}

impl super::RuntimeHostData {
    pub(crate) async fn write_image_attachment(
        &self,
        bytes: Vec<u8>,
        media_type: String,
    ) -> Result<hull_core::ArtifactRef, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.write_image_attachment(bytes, media_type).await })
            .await
            .map_err(|_| "Hull stopped before the image could be attached.".to_owned())?
            .map_err(|_| {
                "The image could not be attached. Choose a PNG or JPEG of at most 5 MiB.".to_owned()
            })
    }

    pub(crate) async fn write_file_attachment(
        &self,
        bytes: Vec<u8>,
    ) -> Result<hull_core::ArtifactRef, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.write_file_attachment(bytes).await })
            .await
            .map_err(|_| "Hull stopped before the file could be attached.".to_owned())?
            .map_err(|error| match error {
                hull_runtime::RuntimeError::FileTooLarge => {
                    "File exceeds 5 MiB. Choose a smaller file.".to_owned()
                }
                _ => "The file could not be attached.".to_owned(),
            })
    }

    pub(crate) async fn send_seat_message(
        &self,
        target: crate::seat_view::SeatViewTarget,
        project_seat: Option<(RuntimeProjectData, hull_core::SeatView)>,
        text: String,
        run: RunId,
        attachment: Option<hull_core::ContentBlock>,
        host_mcp_project: Option<ProjectId>,
    ) -> Result<SeatMessageResult, String> {
        match (target.project, project_seat, host_mcp_project) {
            (Some(project), Some((data, seat)), None)
                if target.seat != self.hull_seat_id()
                    && data.project() == project
                    && seat.project == project
                    && seat.seat == target.seat =>
            {
                data.send_seat_message(seat, text, run, attachment).await
            }
            (None, None, host_mcp_project) if target.seat == self.hull_seat_id() => {
                let text = text.trim().to_owned();
                if text.is_empty() && attachment.is_none() {
                    return Err("Write a message for Hull.".to_owned());
                }
                let route = super::RuntimeModelData::new(self.clone(), None)
                    .resolve_seat_route(target.seat)
                    .await?;
                let mut blocks = if text.is_empty() {
                    Vec::new()
                } else {
                    message_blocks(None, text)
                };
                if let Some(attachment) = attachment {
                    blocks.push(attachment);
                }
                self.dispatch_seat_message(
                    DeliverSeatMessageInput {
                        seat: target.seat,
                        message: Message::new(MessageId::new(), Role::User, blocks),
                        execution: SeatMessageExecution {
                            run,
                            work: None,
                            route: route.route,
                            max_output_tokens: None,
                        },
                    },
                    host_mcp_project,
                )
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
            .spawn(async move { runtime.active_seat_run(target.project, target.seat).await })
            .await
        {
            Ok(Ok(state)) => Ok(state),
            _ => Err(ViewError::Unknown),
        }
    }

    fn spawn_seat_message_delivery(
        &self,
        input: DeliverSeatMessageInput,
        host_mcp_project: Option<ProjectId>,
        cancellation: tokio_util::sync::CancellationToken,
        guard: impl Send + 'static,
        channels: (
            oneshot::Sender<StartedSeatMessage>,
            oneshot::Sender<SeatMessageCompletion>,
        ),
    ) {
        let (started_tx, completion_tx) = channels;
        let runtime = self.runtime.clone();
        self.executor.spawn(async move {
            let _guard = guard;
            let delivery = async {
                let handle = match host_mcp_project {
                    Some(project) => {
                        runtime
                            .send_hull_message_with_project_mcp(input, project, cancellation)
                            .await
                    }
                    None => {
                        runtime
                            .send_to_seat_with_cancellation(input, cancellation)
                            .await
                    }
                };
                let (started_receipt, run_completion, provisional) = match handle {
                    Ok(handle) => (
                        handle.admitted,
                        handle.completion,
                        RunProvisionalReceiver::PerRun(handle.deltas),
                    ),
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
                drop(started_tx.send(Ok((admitted, provisional))));
                run_completion
                    .await
                    .map_err(|_| hull_runtime::RuntimeError::StoreWorkerFailed)?
            };
            let result = delivery.await;
            // The mounted stream owns the receiver and observes provider or queue failure.
            drop(completion_tx.send(result.map(|()| hull_core::RunState::Completed)));
        });
    }

    async fn dispatch_seat_message(
        &self,
        input: DeliverSeatMessageInput,
        host_mcp_project: Option<ProjectId>,
    ) -> Result<SeatMessageResult, String> {
        let cancellation = tokio_util::sync::CancellationToken::new();
        let guard = self
            .tracker
            .begin_cancellable_operation(cancellation.clone())
            .ok_or_else(|| "Hull is shutting down. Reopen Hull to send a message.".to_owned())?;
        if let Some(project) = host_mcp_project {
            let runtime = self.runtime.clone();
            let contexts = self.project_contexts.clone();
            let opening = self.tracker.begin_operation().ok_or_else(|| {
                "Hull is shutting down. Reopen Hull to send a message.".to_owned()
            })?;
            self.executor
                .spawn(async move {
                    let _opening = opening;
                    match runtime.project_is_archived(project).await {
                        Ok(false) => contexts.ensure(project).await,
                        Ok(true) => Err("The selected project is no longer available. Choose another project or select No project.".to_owned()),
                        Err(error) => Err(seat_message_admission_error(true, Some(error))),
                    }
                })
                .await
                .map_err(|_| "Hull stopped before opening the selected project.".to_owned())??;
        }
        let project = input.execution.work.map(|(scope, _)| scope.project());
        let task = input.execution.work.map(|(_, task)| task);
        let owner = input.seat;
        let run = input.execution.run;
        let tool_activity = self
            .runtime
            .prepare_tool_activity(run)
            .inspect_err(|error| tracing::warn!(%error, "Could not prepare seat tool activity"))
            .ok();
        let (started_tx, started) = oneshot::channel::<StartedSeatMessage>();
        let (completion_tx, completion) = oneshot::channel();
        self.spawn_seat_message_delivery(
            input,
            host_mcp_project,
            cancellation,
            guard,
            (started_tx, completion_tx),
        );
        receive_seat_message(
            (project, task, owner, run),
            started,
            completion,
            tool_activity,
            host_mcp_project.is_some(),
        )
        .await
    }
}

fn seat_message_admission_error(has_project_scope: bool, error: Option<RuntimeError>) -> String {
    if has_project_scope && let Some(error) = error {
        if matches!(
            error,
            RuntimeError::ProjectRootChanged | RuntimeError::InvalidProjectRoot
        ) {
            return "The selected project folder changed or is unavailable. Reopen the project before sending.".to_owned();
        }
        if error.is_project_archived()
            || error.store_error_kind() == Some(RuntimeStoreErrorKind::ProjectNotFound)
        {
            return "The selected project is no longer available. Choose another project or select No project.".to_owned();
        }
    }
    "Couldn't confirm the message. Check the transcript before sending again.".to_owned()
}

async fn receive_seat_message(
    expected: (
        Option<hull_core::ProjectId>,
        Option<hull_core::TaskId>,
        hull_core::SeatId,
        RunId,
    ),
    mut started: oneshot::Receiver<StartedSeatMessage>,
    mut completion: oneshot::Receiver<SeatMessageCompletion>,
    tool_activity: Option<hull_runtime::ToolActivitySubscription>,
    has_project_scope: bool,
) -> Result<SeatMessageResult, String> {
    let (project, task, owner, run) = expected;
    tokio::select! {
        receipt = &mut started => match receipt {
            Ok(Ok((event, provisional))) if event.project == project && event.task == task && event.owner == owner && event.run == run => {
                Ok(SeatMessageResult::Started(StartedRun {
                    project, task, owner, run, attempt: event.attempt, tool_activity, provisional, completion,
                }))
            }
            Ok(Ok(_)) => Err("Hull stopped before the run could be observed.".to_owned()),
            Ok(Err(error)) => Err(seat_message_admission_error(has_project_scope, Some(error))),
            Err(_) => Err("Hull stopped before the run could be observed.".to_owned()),
        },
        result = &mut completion => {
            let result = result.map_err(|_| "Hull stopped before the message could be confirmed.".to_owned())?;
            let (event, provisional) = match started.try_recv() {
                Ok(Ok((event, provisional))) if event.project == project && event.task == task && event.owner == owner && event.run == run => (event, provisional),
                Ok(Err(error)) => return Err(seat_message_admission_error(has_project_scope, Some(error))),
                _ => return Err(seat_message_admission_error(has_project_scope, None)),
            };
            let (sender, completion) = oneshot::channel();
            drop(sender.send(result));
            Ok(SeatMessageResult::Started(StartedRun {
                project,
                task,
                owner,
                run,
                attempt: event.attempt,
                tool_activity,
                provisional,
                completion,
            }))
        }
    }
}
