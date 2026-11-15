use super::{ToolBackend, ToolRegistration, schema, tool_error};
use crate::{
    CommandId, ContentBlock, DeliverSeatMessageInput, Runtime, RuntimeError, SeatMessageDelivery,
    SeatMessageExecution, ToolExecutionContext,
};
use hull_core::CreateWorkInput;
use hull_core::{
    Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId, Timestamp, ToolCall,
    ToolOutcome, ToolSchema,
};
use hull_store::PendingMessage;
use serde::Deserialize;
use tokio::sync::broadcast;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SendMessageFailure {
    BeforePersistence,
    PersistenceUnknown,
}

impl SendMessageFailure {
    fn from_persistence(error: &RuntimeError) -> Self {
        match error {
            RuntimeError::ShuttingDown | RuntimeError::StoreWorkerAdmissionFailed => {
                Self::BeforePersistence
            }
            _ => Self::PersistenceUnknown,
        }
    }
}

impl From<RuntimeError> for SendMessageFailure {
    fn from(_: RuntimeError) -> Self {
        Self::BeforePersistence
    }
}

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendMessageArguments {
    to: Option<String>,
    project_id: Option<ProjectId>,
    seat_id: Option<SeatId>,
    text: String,
}

pub(crate) struct SendSeatMessageInput<'a> {
    pub project: Option<ProjectId>,
    pub from_seat: SeatId,
    pub to: &'a str,
    pub target: Option<(ProjectId, SeatId)>,
    pub content: (String, Option<String>),
    pub run: Option<RunId>,
}

pub(crate) fn tool_schema() -> ToolSchema {
    schema(
        "send_message",
        serde_json::json!({
            "type": "object",
            "description": "Send a message to another seat. Use to for a teammate or Hull; Hull can also address a project lead by name. For any project seat specify project_id and seat_id together. Successful calls create new messages; wait for a reply rather than resending.",
            "properties": {
                "to": {"type": "string", "description": "A teammate, Hull, or `<project name> lead`."},
                "project_id": {"type": "string", "description": "Target project ID, together with seat_id."},
                "seat_id": {"type": "string", "description": "Target seat ID within project_id."},
                "text": {"type": "string", "description": "The message."}
            },
            "required": ["text"],
            "additionalProperties": false
        }),
    )
}

impl ToolRegistration {
    /// Registers `send_message`, which every seat uses to reach another seat in its project.
    #[must_use]
    pub fn project_send_message(project: ProjectId) -> Self {
        let schema = tool_schema();
        Self {
            backend: ToolBackend::ProjectSendMessage { project },
            schema,
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep recipient validation and delivery outcomes together for the model."
)]
pub(crate) async fn send_message(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
) -> ToolOutcome {
    let Ok(arguments) = serde_json::from_value::<SendMessageArguments>(call.arguments().clone())
    else {
        return tool_error("invalid_message", "Send `to` and `text`, both strings.");
    };
    if arguments.text.trim().is_empty() {
        return tool_error("invalid_message", "`text` must not be empty.");
    }
    let project = context.run.project();
    let target = match (
        arguments.project_id,
        arguments.seat_id,
        arguments.to.as_deref(),
    ) {
        (Some(project), Some(seat), None) => Some((project, seat)),
        (None, None, Some(to)) if !to.trim().is_empty() => None,
        _ => {
            return tool_error(
                "invalid_message",
                "Provide either `to` or both `project_id` and `seat_id`.",
            );
        }
    };
    let to = arguments.to.as_deref().unwrap_or("the selected seat");
    if context.run.owner == runtime.hull_seat_id() && to.trim().eq_ignore_ascii_case("hull") {
        return tool_error("unknown_recipient", "Hull cannot send itself a message.");
    }
    match runtime
        .send_seat_message(SendSeatMessageInput {
            project,
            from_seat: context.run.owner,
            to,
            target,
            content: (arguments.text, None),
            run: Some(context.run.run),
        })
        .await
    {
        Ok(Some((seat, task))) => {
            let task = task.map_or_else(String::new, |task| format!(", task {task}"));
            let reply = if project.is_none() {
                "The lead can reply in this chat. "
            } else {
                ""
            };
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: format!(
                        "Message accepted for delivery to {to} (seat {seat}{task}). {reply}Do not resend while waiting for a reply."
                    ),
                }],
            }
        }
        Ok(None) => tool_error(
            "unknown_recipient",
            format!("No unique recipient matches `{to}`."),
        ),
        Err(SendMessageFailure::BeforePersistence) => {
            tool_error("send_failed", "The message was not saved.")
        }
        Err(SendMessageFailure::PersistenceUnknown) => tool_error(
            "send_outcome_unknown",
            "The message may or may not have been saved. Check the recipient's seat before resending.",
        ),
    }
}

/// Names the sender so the receiver can act on the message and reply with `send_message`.
fn framed_text(sender: &str, text: &str) -> String {
    format!("Message from {sender}:\n\n{text}")
}

impl Runtime {
    /// Saves a message for the seat named `to` and starts its delivery in the background.
    /// Returns `None` when `to` is not exactly one seat the sender can reach: a seat in the
    /// sender's project (or "hull"), or, for the Hull lead, a project's lead.
    pub(crate) async fn send_seat_message(
        &self,
        input: SendSeatMessageInput<'_>,
    ) -> Result<Option<(SeatId, Option<TaskId>)>, SendMessageFailure> {
        let SendSeatMessageInput {
            project,
            from_seat,
            to,
            target,
            content: (text, display_text),
            run,
        } = input;
        let recipient = if let Some((project, seat)) = target {
            Some((Some(project), seat))
        } else {
            match project {
                _ if to.trim().eq_ignore_ascii_case("hull") => Some((None, self.hull_seat_id())),
                Some(project) => {
                    // This tool runs in an admitted turn, including while shutdown drains it.
                    let seats = self
                        .store_call(move |store| store.seat_view_snapshot(project, 500))
                        .await?
                        .seats;
                    let mut matches = seats
                        .iter()
                        .filter(|seat| seat.display_name.eq_ignore_ascii_case(to.trim()));
                    match (matches.next(), matches.next()) {
                        (Some(target), None) => Some((Some(project), target.seat)),
                        _ => None,
                    }
                }
                None => self
                    .project_lead_named(to)
                    .await?
                    .map(|(project, seat)| (Some(project), seat)),
            }
        };
        let Some((project, seat)) = recipient else {
            return Ok(None);
        };
        let message = PendingMessage {
            id: MessageId::new(),
            seat,
            work: project.map(|project| (project, TaskId::new())),
            from_seat,
            text,
            display_text,
            created_at: Timestamp::now(),
        };
        let work = message_work(&message)?;
        let input = if let Some((project, task)) = message.work {
            let (sender, label) = self.sender_label(Some(project), from_seat).await?;
            let mut framed = Message::new(
                message.id,
                Role::User,
                vec![ContentBlock::Text {
                    text: framed_text(&sender, &message.text),
                }],
            )
            .with_sender_label(label);
            if let Some(display) = &message.display_text {
                framed = framed.with_display_text(display.clone());
            }
            Some(
                self.write_task_execution_input_artifact(project, task, vec![framed])
                    .await?,
            )
        } else {
            None
        };
        let stored = message.clone();
        self.store_change(project, None, move |store| {
            if let Some(run) = run {
                store.insert_pending_message_for_run(&stored, work.as_ref(), input.as_ref(), run)
            } else {
                store.insert_pending_message(&stored, work.as_ref(), input.as_ref())
            }
        })
        .await
        .map_err(|error| SendMessageFailure::from_persistence(&error))?;
        let task = message.work.map(|(_, task)| task);
        self.spawn_delivery(message);
        Ok(Some((seat, task)))
    }

    /// Opens every project with undelivered messages, which delivers them, so a message queued
    /// before a restart reaches its seat without the user opening the project.
    ///
    /// # Errors
    /// Returns an error if the Store cannot list the projects.
    pub async fn open_projects_with_pending_messages(
        &self,
        data_dir: &std::path::Path,
    ) -> Result<(), RuntimeError> {
        let projects = self
            .store_call(|store| store.projects_with_pending_messages())
            .await?;
        for project in projects {
            if let Err(error) = self.register_host_project_context(data_dir, project).await {
                tracing::warn!(%project, %error, "project with pending messages could not be opened");
            }
        }
        self.deliver_pending_messages(None);
        Ok(())
    }

    /// Delivers every message that was saved but never handed to a seat's turn.
    pub(crate) fn deliver_pending_messages(&self, project: Option<ProjectId>) {
        let runtime = self.clone();
        tokio::spawn(async move {
            match runtime
                .store_call(move |store| store.pending_messages(project))
                .await
            {
                Ok(messages) => {
                    for message in messages {
                        runtime.spawn_delivery(message);
                    }
                }
                Err(error) => tracing::warn!(%error, "pending messages could not be read"),
            }
        });
    }

    fn spawn_delivery(&self, message: PendingMessage) {
        let runtime = self.clone();
        tokio::spawn(async move {
            if let Err(error) = runtime.deliver_pending_message(message).await {
                tracing::warn!(%error, "message delivery did not complete");
            }
        });
    }

    async fn deliver_pending_message(&self, message: PendingMessage) -> Result<(), RuntimeError> {
        let (id, seat, work, from_seat) =
            (message.id, message.seat, message.work, message.from_seat);
        let pinned = if let Some((project, task)) = work {
            match self.task_execution_input(project, task).await {
                Ok(pinned) => match pinned.messages.as_slice() {
                    [message] if message.id() == id && message.role() == Role::User => {
                        Some(message.clone())
                    }
                    _ => return Err(RuntimeError::InvalidWorkExecutionInput),
                },
                // Previously saved pending messages may not have a pin; preserve their delivery.
                Err(RuntimeError::Store(hull_store::StoreError::WorkExecutionInputNotFound)) => {
                    None
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        let initial_message = if let Some(pinned) = pinned {
            pinned
        } else {
            let (sender, label) = self
                .sender_label(work.map(|(project, _)| project), from_seat)
                .await?;
            let mut framed = Message::new(
                id,
                Role::User,
                vec![ContentBlock::Text {
                    text: framed_text(&sender, &message.text),
                }],
            )
            .with_sender_label(label);
            if let Some(display) = &message.display_text {
                framed = framed.with_display_text(display.clone());
            }
            framed
        };
        let run = RunId::new();
        let execution = match work {
            Some((project, task)) => SeatMessageExecution {
                run,
                work: Some((
                    Scope::new(project, None, None)
                        .map_err(|_| RuntimeError::InvalidSeatMessage)?,
                    task,
                )),
                route: crate::RouteId::from("seat-model-selection"),
                max_output_tokens: None,
            },
            None => self.hull_lead_execution(run)?,
        };
        let input = DeliverSeatMessageInput {
            command_id: CommandId::from_uuid(uuid::Uuid::new_v5(&id.as_uuid(), b"deliver")),
            seat,
            message: initial_message,
            execution,
        };
        self.wait_for_handoff(input, run, message).await
    }

    /// Who a message is from, in words the receiving seat can answer.
    async fn sender_label(
        &self,
        recipient_project: Option<ProjectId>,
        from_seat: SeatId,
    ) -> Result<(String, String), RuntimeError> {
        self.store_call(move |store| store.message_sender_label(recipient_project, from_seat))
            .await
    }

    /// Starts the seat's turn and returns once the message is part of it.
    async fn wait_for_handoff(
        &self,
        input: DeliverSeatMessageInput,
        run: RunId,
        pending_message: PendingMessage,
    ) -> Result<(), RuntimeError> {
        let mut admitted = self.subscribe_run_admitted();
        let runtime = self.clone();
        let mut delivery = tokio::spawn(async move {
            match runtime
                .send_to_seat_with_pending(input, Some(pending_message))
                .await?
            {
                SeatMessageDelivery::Queued {
                    started,
                    completion,
                    ..
                } => {
                    started.await.map_err(|_| RuntimeError::RunNotActive)??;
                    completion.await.map_err(|_| RuntimeError::RunNotActive)?
                }
                SeatMessageDelivery::Submitted { .. } => Ok(()),
            }
        });
        loop {
            tokio::select! {
                event = admitted.recv() => match event {
                    Ok(event) if event.run == run => break,
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return Err(RuntimeError::RunNotActive),
                },
                result = &mut delivery => {
                    result.map_err(|_| RuntimeError::StoreWorkerFailed)??;
                    break;
                }
            }
        }
        Ok(())
    }
}

/// The task that receives a message, created together with the saved message. The Hull lead
/// has no tasks.
fn message_work(message: &PendingMessage) -> Result<Option<CreateWorkInput>, RuntimeError> {
    let Some((project, task)) = message.work else {
        return Ok(None);
    };
    Ok(Some(CreateWorkInput {
        command_id: CommandId::from_uuid(message.id.as_uuid()),
        task,
        scope: Scope::new(project, None, None).map_err(|_| RuntimeError::InvalidSeatMessage)?,
        title: message
            .text
            .lines()
            .next()
            .unwrap_or(&message.text)
            .chars()
            .take(96)
            .collect(),
        outcome: message.text.clone(),
        done_condition: "The message is handled and any reply it needs has been sent.".into(),
        owner: message.seat,
        source_revision: None,
    }))
}

impl Runtime {
    /// The Hull lead has no saved model selection, so it runs on the host's default route.
    fn hull_lead_execution(&self, run: RunId) -> Result<SeatMessageExecution, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        let settings = registry
            .host_settings
            .ok_or(RuntimeError::SeatModelRouteUnavailable)?;
        let Some(route) = settings.default_route else {
            return Err(RuntimeError::SeatModelRouteUnavailable);
        };
        Ok(SeatMessageExecution {
            run,
            work: None,
            route,
            max_output_tokens: None,
        })
    }
}
