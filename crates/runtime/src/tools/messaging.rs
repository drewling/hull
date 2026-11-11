use super::{
    RuntimeTool, ToolFuture, ToolInvocation, ToolRegistration, ToolScope, schema, tool_error,
};
use crate::{
    CommandId, ContentBlock, DeliverSeatMessageInput, Runtime, RuntimeError, SeatMessageDelivery,
    SeatMessageExecution, ToolExecutionContext,
};
use hull_core::{
    Message, MessageId, ProjectId, QueueItemId, Role, RunId, Scope, SeatId, TaskId, Timestamp,
    ToolCall, ToolOutcome, ToolSchema,
};
use hull_store::{CreateWorkInput, PendingMessage};
use serde::Deserialize;
use tokio::sync::broadcast;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendMessageArguments {
    to: String,
    text: String,
}

impl ToolRegistration {
    /// Registers `send_message`, which every seat uses to reach another seat in its project.
    #[must_use]
    pub fn project_send_message(project: ProjectId) -> Self {
        let schema = schema(
            "send_message",
            serde_json::json!({
                "type": "object",
                "description": "Send a message to another seat in this project, such as its lead. An idle seat starts a turn with it; a busy seat gets it at its next turn. Replies arrive as messages: the receiver calls send_message back.",
                "properties": {
                    "to": {"type": "string", "description": "The name of a seat in this project."},
                    "text": {"type": "string", "description": "The message."}
                },
                "required": ["to", "text"],
                "additionalProperties": false
            }),
        );
        Self::new(std::sync::Arc::new(super::messaging::ProjectSendMessage {
            schema,
            project,
        }))
    }
}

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
    match runtime
        .send_seat_message(project, context.run.owner, &arguments.to, arguments.text)
        .await
    {
        Ok(true) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Message sent to {}.", arguments.to),
            }],
        },
        Ok(false) => tool_error(
            "unknown_recipient",
            if project.is_some() {
                format!(
                    "No seat named `{}` in this project, or the name matches more than one.",
                    arguments.to
                )
            } else {
                format!(
                    "No project lead matches `{}`. Use list_projects and address `<project name> lead`.",
                    arguments.to
                )
            },
        ),
        Err(_) => tool_error("send_failed", "The message could not be saved."),
    }
}

/// Names the sender so the receiver can act on the message and reply with `send_message`.
fn framed_text(sender: &str, text: &str) -> String {
    format!("Message from {sender}:\n\n{text}")
}

impl Runtime {
    /// Saves a message for the seat named `to` and starts its delivery in the background.
    /// Returns `false` when `to` is not exactly one seat the sender can reach: a seat in the
    /// sender's project (or "hull"), or, for the Hull lead, a project's lead.
    pub(crate) async fn send_seat_message(
        &self,
        project: Option<ProjectId>,
        from_seat: SeatId,
        to: &str,
        text: String,
    ) -> Result<bool, RuntimeError> {
        let recipient = match project {
            _ if to.trim().eq_ignore_ascii_case("hull") && from_seat != SeatId::HULL_LEAD => {
                Some((None, SeatId::HULL_LEAD))
            }
            Some(project) => {
                let seats = self.seat_view_snapshot(project, 500).await?.seats;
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
        };
        let Some((project, seat)) = recipient else {
            return Ok(false);
        };
        let message = PendingMessage {
            id: MessageId::new(),
            seat,
            work: project.map(|project| (project, TaskId::new())),
            from_seat,
            text,
            created_at: Timestamp::now(),
        };
        let work = message_work(&message)?;
        let stored = message.clone();
        self.store_call(move |store| store.insert_pending_message(&stored, work.as_ref()))
            .await?;
        self.spawn_delivery(message);
        Ok(true)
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
                tracing::warn!(%error, "message stays saved and is delivered at the next startup");
            }
        });
    }

    async fn deliver_pending_message(&self, message: PendingMessage) -> Result<(), RuntimeError> {
        let PendingMessage {
            id,
            seat,
            work,
            from_seat,
            text,
            ..
        } = message;
        let sender = self
            .sender_label(work.map(|(project, _)| project), from_seat)
            .await?;
        let framed = framed_text(&sender, &text);
        let run = RunId::new();
        let execution = match work {
            Some((project, task)) => {
                let (route, route_source) =
                    crate::generation_commands::seat_selection_placeholder_route()?;
                SeatMessageExecution {
                    run,
                    work: Some((
                        Scope::new(project, None, None)
                            .map_err(|_| RuntimeError::InvalidSeatMessage)?,
                        task,
                    )),
                    route,
                    route_source,
                    max_output_tokens: None,
                }
            }
            None => self.hull_lead_execution(run)?,
        };
        let input = DeliverSeatMessageInput {
            command_id: CommandId::from_uuid(uuid::Uuid::new_v5(&id.as_uuid(), b"deliver")),
            seat,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text { text: framed }],
            ),
            execution,
        };
        self.wait_for_handoff(input, run).await?;
        self.store_call(move |store| store.delete_pending_message(id))
            .await
    }

    /// Who a message is from, in words the receiving seat can answer.
    async fn sender_label(
        &self,
        recipient_project: Option<ProjectId>,
        from_seat: SeatId,
    ) -> Result<String, RuntimeError> {
        if from_seat == SeatId::HULL_LEAD {
            return Ok("Hull, the Hull lead".to_owned());
        }
        if let Some(project) = recipient_project {
            let seats = self.seat_view_snapshot(project, 500).await?.seats;
            let name = seats
                .iter()
                .find(|candidate| candidate.seat == from_seat)
                .map_or_else(
                    || from_seat.to_string(),
                    |sender| sender.display_name.clone(),
                );
            return Ok(format!("{name} (a teammate on this project)"));
        }
        let label = self
            .store_call(move |store| store.seat_label(from_seat))
            .await?;
        Ok(match label {
            Some((name, Some(project))) => format!("{name} on {project}"),
            Some((name, None)) => name,
            None => from_seat.to_string(),
        })
    }

    /// Starts the seat's turn and returns once the message is part of it.
    async fn wait_for_handoff(
        &self,
        input: DeliverSeatMessageInput,
        run: RunId,
    ) -> Result<(), RuntimeError> {
        let mut admitted = self.subscribe_run_admitted();
        let runtime = self.clone();
        let mut delivery = tokio::spawn(async move {
            if input.project().is_some() {
                runtime
                    .deliver_seat_message_with_seat_model_selection(input)
                    .await
            } else {
                runtime.deliver_seat_message(input).await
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
                    match result.map_err(|_| RuntimeError::StoreWorkerFailed)?? {
                        SeatMessageDelivery::Queued { started, .. } => {
                            started.await.map_err(|_| RuntimeError::RunNotActive)??;
                        }
                        SeatMessageDelivery::Submitted { .. } => {}
                    }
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
        first_obligation: QueueItemId::new(),
        owner: message.seat,
        source_revision: None,
    }))
}

impl Runtime {
    /// A message from the user to the Hull lead. It runs through the same seat loop as every
    /// seat, as a Host run with no project and no task, and waits its turn when the Hull lead is
    /// busy.
    ///
    /// # Errors
    /// Returns an error if `seat` is not the Hull lead, `text` is empty, no default route is
    /// configured, or admission fails.
    pub async fn send_to_seat(
        &self,
        seat: SeatId,
        text: String,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        if seat != SeatId::HULL_LEAD {
            return Err(RuntimeError::InvalidSeatMessage);
        }
        let input = DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text { text }],
            ),
            execution: self.hull_lead_execution(RunId::new())?,
        };
        self.deliver_seat_message(input).await
    }

    /// The Hull lead has no saved model selection, so it runs on the host's default route.
    fn hull_lead_execution(&self, run: RunId) -> Result<SeatMessageExecution, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        let settings = registry
            .host_settings
            .ok_or(RuntimeError::SeatModelRouteUnavailable)?;
        let (Some(route), Some(route_source)) = (settings.default_route, settings.route_source)
        else {
            return Err(RuntimeError::SeatModelRouteUnavailable);
        };
        Ok(SeatMessageExecution {
            run,
            work: None,
            route,
            route_source,
            max_output_tokens: None,
        })
    }
}

pub(super) struct ProjectSendMessage {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectSendMessage {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn scope(&self) -> ToolScope {
        ToolScope::Project(self.project)
    }
    fn execute<'a>(&'a self, runtime: &'a Runtime, invocation: ToolInvocation) -> ToolFuture<'a> {
        Box::pin(async move {
            let ToolInvocation {
                context: tool_execution_context,
                call,
                ..
            } = invocation;
            Ok(crate::tools::messaging::send_message(runtime, tool_execution_context, &call).await)
        })
    }
}
