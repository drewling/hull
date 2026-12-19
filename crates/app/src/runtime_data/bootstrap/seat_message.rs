use super::{
    QueuedMessage, QueuedSeatMessage, RunProvisionalReceiver, RuntimeProjectData,
    SeatMessageResult, StartedRun, TakenBackMessage, message_blocks,
};
use hull_core::{Message, MessageId, Role, RunId, ViewError};
use hull_runtime::{DeliverSeatMessageInput, SeatMessageExecution};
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
        steer_busy: bool,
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
            self.clear_chat(Some(self.project), seat.seat).await?;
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

        self.send_active_task_message(seat, message, run, steer_busy)
            .await
    }

    async fn send_active_task_message(
        &self,
        seat: hull_core::SeatView,
        message: Message,
        run: RunId,
        steer_busy: bool,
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
        self.host_data()
            .dispatch_seat_message_with_busy_delivery(input, steer_busy)
            .await
    }
}

impl super::RuntimeHostData {
    /// The saved bytes of an image a message cites, to show it in chat.
    pub(crate) async fn message_image(
        &self,
        message: MessageId,
        artifact: hull_core::ArtifactRef,
    ) -> Result<std::sync::Arc<[u8]>, String> {
        let runtime = self.runtime.clone();
        let one = Message::new(
            message,
            Role::User,
            vec![hull_core::ContentBlock::Image { artifact }],
        );
        self.executor
            .spawn(async move { runtime.load_image_attachments(&[one], &[]).await })
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|files| files.into_iter().next())
            .map(|(_, bytes)| bytes)
            .ok_or_else(|| "This image is no longer saved.".to_owned())
    }

    async fn write_image_attachment(
        &self,
        bytes: impl AsRef<[u8]> + Send + 'static,
        media_type: String,
    ) -> Result<hull_core::ArtifactRef, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.write_image_attachment(bytes, media_type).await })
            .await
            .map_err(|_| "Hull stopped before the image could be attached.".to_owned())?
            .map_err(|_| {
                "The image could not be attached. Choose a PNG or JPEG of at most 32 MiB."
                    .to_owned()
            })
    }

    async fn write_file_attachment(
        &self,
        bytes: impl AsRef<[u8]> + Send + 'static,
    ) -> Result<hull_core::ArtifactRef, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.write_file_attachment(bytes).await })
            .await
            .map_err(|_| "Hull stopped before the file could be attached.".to_owned())?
            .map_err(|error| match error {
                hull_runtime::RuntimeError::FileTooLarge => {
                    "File exceeds 32 MiB. Choose a smaller file.".to_owned()
                }
                _ => "The file could not be attached.".to_owned(),
            })
    }

    /// Stores composer attachments as artifacts and returns the message blocks that cite them.
    pub(crate) async fn attachment_blocks(
        &self,
        attachments: &[std::sync::Arc<super::PendingAttachment>],
    ) -> Result<Vec<hull_core::ContentBlock>, String> {
        let mut blocks = Vec::with_capacity(attachments.len());
        for attachment in attachments {
            // The writer shares the pending buffer instead of copying it.
            let shared = SharedBytes(attachment.clone());
            blocks.push(match &attachment.contents {
                super::AttachmentContent::Image { media_type, .. } => {
                    hull_core::ContentBlock::Image {
                        artifact: self
                            .write_image_attachment(shared, media_type.clone())
                            .await?,
                    }
                }
                super::AttachmentContent::File(_) => hull_core::ContentBlock::File {
                    artifact: self.write_file_attachment(shared).await?,
                    name: attachment.display_name.clone(),
                },
            });
        }
        Ok(blocks)
    }

    pub(crate) async fn send_seat_message(
        &self,
        target: crate::seat_view::SeatViewTarget,
        project_seat: Option<(RuntimeProjectData, hull_core::SeatView)>,
        text: String,
        run: RunId,
        attachments: Vec<hull_core::ContentBlock>,
    ) -> Result<SeatMessageResult, String> {
        self.send_seat_message_with_busy_delivery(
            target,
            project_seat,
            text,
            run,
            attachments,
            false,
        )
        .await
    }

    pub(crate) async fn send_seat_message_with_busy_delivery(
        &self,
        target: crate::seat_view::SeatViewTarget,
        project_seat: Option<(RuntimeProjectData, hull_core::SeatView)>,
        text: String,
        run: RunId,
        attachments: Vec<hull_core::ContentBlock>,
        steer_busy: bool,
    ) -> Result<SeatMessageResult, String> {
        match (target.project, project_seat) {
            (Some(project), Some((data, seat)))
                if target.seat != self.hull_seat_id()
                    && data.project() == project
                    && seat.project == project
                    && seat.seat == target.seat =>
            {
                data.send_seat_message_with_busy_delivery(seat, text, run, attachments, steer_busy)
                    .await
            }
            (None, None) if target.seat == self.hull_seat_id() => {
                let text = text.trim().to_owned();
                if text.is_empty() && attachments.is_empty() {
                    return Err("Write a message for Hull.".to_owned());
                }
                if attachments.is_empty()
                    && hull_runtime::commands::parse_clear_command(&text)
                        .map_err(|error| error.to_string())?
                {
                    self.clear_chat(None, target.seat).await?;
                    return Ok(SeatMessageResult::Cleared);
                }
                let route = super::RuntimeModelData::new(self.clone(), None)
                    .resolve_seat_route(target.seat)
                    .await?;
                let mut blocks = if text.is_empty() {
                    Vec::new()
                } else {
                    message_blocks(None, text)
                };
                blocks.extend(attachments);
                self.dispatch_seat_message_with_busy_delivery(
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
                    steer_busy,
                )
                .await
            }
            _ => Err("This chat no longer matches the selected seat.".to_owned()),
        }
    }

    /// The messages waiting for the busy seat, in the order it will read them.
    pub(crate) fn queued_seat_messages(
        &self,
        target: crate::seat_view::SeatViewTarget,
    ) -> Result<Vec<QueuedMessage>, String> {
        Ok(self
            .runtime
            .queued_seat_messages(target.project, target.seat)
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|queued| QueuedMessage {
                run: queued.run,
                steering: queued.steering,
                text: user_text(&queued.message),
                sender: (!queued.from_user).then(|| {
                    crate::format::without_control_and_bidi(
                        queued.message.sender_label().unwrap_or("A teammate"),
                    )
                }),
            })
            .collect())
    }

    pub(crate) fn steer_queued_seat_message(&self, run: RunId) -> Result<bool, String> {
        self.runtime
            .steer_queued_seat_message(run)
            .map_err(|error| error.to_string())
    }

    /// Takes back a message still waiting for its busy seat and returns what the user wrote; None
    /// once the seat has read it.
    pub(crate) async fn take_back_seat_message(
        &self,
        run: RunId,
    ) -> Result<Option<TakenBackMessage>, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                Ok::<_, hull_runtime::RuntimeError>(
                    match runtime.take_back_seat_message(run).await? {
                        Some(message) => Some(composer_message(&runtime, &message).await),
                        None => None,
                    },
                )
            })
            .await
            .map_err(|_| "Hull stopped before the message could be taken back.".to_owned())?
            .map_err(|error| error.to_string())
    }

    /// Ends the seat's chat at `message`. A rewound user message comes back for the composer; a
    /// kept agent reply returns None.
    pub(crate) async fn rewind_chat(
        &self,
        target: crate::seat_view::SeatViewTarget,
        message: MessageId,
    ) -> Result<Option<TakenBackMessage>, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                Ok::<_, hull_runtime::RuntimeError>(
                    match runtime
                        .rewind_chat(target.project, target.seat, message)
                        .await?
                    {
                        Some(message) => Some(composer_message(&runtime, &message).await),
                        None => None,
                    },
                )
            })
            .await
            .map_err(|_| "Hull stopped before the chat could be rewound.".to_owned())?
            .map_err(|error| match error {
                hull_runtime::RuntimeError::RewindWhileRunActive => error.to_string(),
                error => format!("The chat could not be rewound: {error}"),
            })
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
        cancellation: tokio_util::sync::CancellationToken,
        guard: impl Send + 'static,
        channels: (
            oneshot::Sender<()>,
            oneshot::Sender<StartedSeatMessage>,
            oneshot::Sender<SeatMessageCompletion>,
        ),
        steer_busy: bool,
    ) {
        let (queued_tx, started_tx, completion_tx) = channels;
        let runtime = self.runtime.clone();
        self.executor.spawn(async move {
            let _guard = guard;
            let delivery = async {
                let handle = runtime
                    .send_to_seat_with_cancellation_and_busy_delivery(
                        input,
                        cancellation,
                        steer_busy,
                    )
                    .await;
                let (started_receipt, run_completion, provisional) = match handle {
                    Ok(handle) => {
                        if handle.queued {
                            // The sender's caller may have stopped waiting; it then needs no notice.
                            queued_tx.send(()).ok();
                        }
                        (
                            handle.admitted,
                            handle.completion,
                            RunProvisionalReceiver::PerRun(handle.deltas),
                        )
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
    ) -> Result<SeatMessageResult, String> {
        self.dispatch_seat_message_with_busy_delivery(input, false)
            .await
    }

    async fn dispatch_seat_message_with_busy_delivery(
        &self,
        input: DeliverSeatMessageInput,
        steer_busy: bool,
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
        let (queued_tx, queued) = oneshot::channel();
        let (started_tx, started) = oneshot::channel::<StartedSeatMessage>();
        let (completion_tx, completion) = oneshot::channel();
        self.spawn_seat_message_delivery(
            input,
            cancellation,
            guard,
            (queued_tx, started_tx, completion_tx),
            steer_busy,
        );
        receive_seat_message(
            (project, task, owner, run),
            queued,
            started,
            completion,
            tool_activity,
        )
        .await
    }
}

/// Returns once the seat has read the message, or as soon as the runtime says the seat is busy
/// and the message waits for its turn.
async fn receive_seat_message(
    expected: SeatMessageIdentity,
    mut queued: oneshot::Receiver<()>,
    started: oneshot::Receiver<StartedSeatMessage>,
    completion: oneshot::Receiver<SeatMessageCompletion>,
    tool_activity: Option<hull_runtime::ToolActivitySubscription>,
) -> Result<SeatMessageResult, String> {
    let run = expected.3;
    let mut admission = Box::pin(await_admission(
        expected,
        started,
        completion,
        tool_activity,
    ));
    // A closed `queued` channel means the seat took the message at once.
    tokio::select! {
        started = &mut admission => started.map(|run| run.map_or(SeatMessageResult::Steered, SeatMessageResult::Started)),
        Ok(()) = &mut queued => Ok(SeatMessageResult::Queued(QueuedSeatMessage { run, admission })),
    }
}

type SeatMessageIdentity = (
    Option<hull_core::ProjectId>,
    Option<hull_core::TaskId>,
    hull_core::SeatId,
    RunId,
);

async fn await_admission(
    expected: SeatMessageIdentity,
    mut started: oneshot::Receiver<StartedSeatMessage>,
    mut completion: oneshot::Receiver<SeatMessageCompletion>,
    tool_activity: Option<hull_runtime::ToolActivitySubscription>,
) -> Result<Option<StartedRun>, String> {
    const UNCONFIRMED: &str =
        "Couldn't confirm the message. Check the transcript before sending again.";
    // Stop drops a message still waiting for the seat's turn; it never reached the seat.
    const STOPPED: &str = "Stopped before this message was sent. Send it again when you're ready.";
    let unconfirmed = |error: &hull_runtime::RuntimeError| {
        if matches!(error, hull_runtime::RuntimeError::RunNotActive) {
            STOPPED.to_owned()
        } else {
            UNCONFIRMED.to_owned()
        }
    };
    let (project, task, owner, run) = expected;
    tokio::select! {
        receipt = &mut started => match receipt {
            Ok(Ok((event, provisional))) if event.project == project && event.task == task && event.owner == owner && event.run == run => {
                Ok(Some(StartedRun {
                    project, task, owner, run, attempt: event.attempt, tool_activity, provisional, completion,
                }))
            }
            Ok(Ok(_)) => Err("Hull stopped before the run could be observed.".to_owned()),
            Ok(Err(hull_runtime::RuntimeError::RunSteered)) => Ok(None),
            Ok(Err(error)) => Err(unconfirmed(&error)),
            Err(_) => Err("Hull stopped before the run could be observed.".to_owned()),
        },
        result = &mut completion => {
            let result = result.map_err(|_| "Hull stopped before the message could be confirmed.".to_owned())?;
            let (event, provisional) = match started.try_recv() {
                Ok(Ok((event, provisional))) if event.project == project && event.task == task && event.owner == owner && event.run == run => (event, provisional),
                Ok(Err(hull_runtime::RuntimeError::RunSteered)) => return Ok(None),
                Ok(Err(error)) => return Err(unconfirmed(&error)),
                _ => return Err(UNCONFIRMED.to_owned()),
            };
            let (sender, completion) = oneshot::channel();
            drop(sender.send(result));
            Ok(Some(StartedRun {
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

/// A pending attachment's bytes, shared with the draft store while they are written.
struct SharedBytes(std::sync::Arc<super::PendingAttachment>);

impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        match &self.0.contents {
            super::AttachmentContent::Image { bytes, .. }
            | super::AttachmentContent::File(bytes) => bytes,
        }
    }
}

/// What the user wrote: the text shown for the message, without any instruction layer ahead of it.
fn user_text(message: &Message) -> String {
    message
        .display_text()
        .map(str::to_owned)
        .or_else(|| {
            message
                .content()
                .iter()
                .rev()
                .find_map(|block| match block {
                    hull_core::ContentBlock::Text { text } => Some(text.clone()),
                    _ => None,
                })
        })
        .unwrap_or_default()
}

/// A user message as the composer takes it back: its text and the files it cited. The action that
/// returned the message is already done, so a file that cannot be loaded is named, not fatal.
async fn composer_message(runtime: &hull_runtime::Runtime, message: &Message) -> TakenBackMessage {
    let mut attachments = Vec::new();
    let mut missing_files = Vec::new();
    for block in message.content() {
        let (artifact, name) = match block {
            hull_core::ContentBlock::Image { artifact } => (artifact, None),
            hull_core::ContentBlock::File { artifact, name } => (artifact, Some(name)),
            _ => continue,
        };
        let display_name = name.cloned().unwrap_or_else(|| "image".to_owned());
        let bytes = if artifact.is_local_file() {
            runtime.load_attachment_bytes(artifact.clone()).await.ok()
        } else {
            let one = Message::new(message.id(), Role::User, vec![block.clone()]);
            runtime
                .load_image_attachments(&[one], &[])
                .await
                .ok()
                .and_then(|files| files.into_iter().find(|(file, _)| file == artifact))
                .map(|(_, bytes)| bytes)
        };
        let Some(bytes) = bytes else {
            missing_files.push(display_name);
            continue;
        };
        attachments.push(std::sync::Arc::new(match name {
            Some(_) => super::PendingAttachment {
                display_name,
                contents: super::AttachmentContent::File(bytes),
            },
            None => super::PendingAttachment {
                display_name,
                contents: super::AttachmentContent::Image {
                    media_type: artifact
                        .media_type
                        .clone()
                        .unwrap_or_else(|| "image/png".to_owned()),
                    bytes,
                },
            },
        }));
    }
    TakenBackMessage {
        text: user_text(message),
        attachments,
        missing_files,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Stop drops a message still queued for a busy seat. Say so instead of "couldn't confirm",
    // which sends the user to check a transcript the message never reached.
    #[tokio::test]
    async fn a_message_dropped_by_stop_says_it_was_stopped() {
        let (started_tx, started) = oneshot::channel::<StartedSeatMessage>();
        let (completion_tx, completion) = oneshot::channel::<SeatMessageCompletion>();
        drop(started_tx.send(Err(hull_runtime::RuntimeError::RunNotActive)));
        drop(completion_tx.send(Err(hull_runtime::RuntimeError::RunNotActive)));
        let (_queued_tx, queued) = oneshot::channel();
        let result = receive_seat_message(
            (None, None, hull_core::SeatId::HULL_LEAD, RunId::new()),
            queued,
            started,
            completion,
            None,
        )
        .await;
        assert_eq!(
            result.err().as_deref(),
            Some("Stopped before this message was sent. Send it again when you're ready.")
        );
    }

    // Take back and Rewind have already changed the conversation when the files load. One that
    // cannot load must not cost the text or the other files.
    #[test]
    fn a_file_that_cannot_be_loaded_is_named_and_the_rest_comes_back() {
        let root = tempfile::tempdir().unwrap();
        let mut host = super::super::test_support::start_test_host(root.path().to_owned()).unwrap();
        let data = host.data();
        let runtime = data.runtime.clone();
        let taken = data.executor.block_on(async {
            let kept = runtime
                .write_file_attachment(b"kept".to_vec())
                .await
                .unwrap();
            let lost = hull_core::ArtifactRef {
                path: hull_core::ProjectRelativePath::new("attachments/gone").unwrap(),
                content_hash: hull_core::ContentHash::sha256(b"gone"),
                media_type: Some("application/octet-stream".into()),
            };
            let file = |artifact, name: &str| hull_core::ContentBlock::File {
                artifact,
                name: name.into(),
            };
            let message = Message::new(
                MessageId::new(),
                Role::User,
                vec![
                    hull_core::ContentBlock::Text {
                        text: "use these".into(),
                    },
                    file(lost, "gone.txt"),
                    file(kept, "kept.txt"),
                ],
            );
            composer_message(&runtime, &message).await
        });
        assert_eq!(taken.text, "use these");
        assert_eq!(taken.missing_files, ["gone.txt"]);
        assert_eq!(
            taken
                .attachments
                .iter()
                .map(|attachment| attachment.display_name.as_str())
                .collect::<Vec<_>>(),
            ["kept.txt"]
        );
        drop(data);
        super::super::test_support::shutdown_test_host(&mut host);
    }
}
