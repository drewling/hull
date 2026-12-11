use super::{ToolRegistration, schema, tool_error};
use crate::runtime_error::RuntimeStoreFailure;
use crate::{
    ContentBlock, DeliverSeatMessageInput, Runtime, RuntimeError, SeatMessageExecution,
    ToolExecutionContext,
};
use hull_core::CreateWorkInput;
use hull_core::{
    Message, MessageId, ProjectId, Role, RunId, RunState, Scope, SeatId, TaskId, Timestamp,
    ToolCall, ToolOutcome, ToolSchema,
};
use hull_store::{PendingMessage, StoreError};
use serde::Deserialize;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SendMessageFailure {
    Failed,
    SelfTarget,
}

impl From<RuntimeError> for SendMessageFailure {
    fn from(_: RuntimeError) -> Self {
        Self::Failed
    }
}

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
    pub name_project: Option<ProjectId>,
    pub content: (String, Option<String>),
    pub run: Option<RunId>,
    /// A task and the seat whose open request it names, so the answer this message brings back
    /// continues that request (see `Runtime::queue_seat_message`).
    pub origin: Option<(TaskId, SeatId)>,
    /// The request this reply settles. Only one reply may settle a request.
    pub settles_request: Option<TaskId>,
}

pub(crate) fn tool_schema() -> ToolSchema {
    schema(
        "send_message",
        serde_json::json!({
            "type": "object",
            "description": "Send a message to another seat. When you finish a message without sending one, your final answer goes back to its sender automatically, so do not send that reply yourself. If you pass the work on, send the result to the original sender when it comes back. Use to for a teammate or Hull. To contact a project's designated lead, provide project_id alone; it is created if not yet initialized. To contact a specific project seat, add either to (the seat name) or seat_id, but not both. Successful calls create new messages; wait for a reply rather than resending. Do not automatically resend a failed call.",
            "properties": {
                "to": {"type": "string", "description": "A teammate, Hull, or `<project name> lead`."},
                "project_id": {"type": "string", "description": "Target project ID. Alone, addresses its designated lead; optionally add to or seat_id for a specific seat."},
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
        Self::new(std::sync::Arc::new(super::SendMessageTool {
            project,
            schema,
        }))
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
    let (target, name_project) = match (
        arguments.project_id,
        arguments.seat_id,
        arguments.to.as_deref(),
    ) {
        (Some(project), Some(seat), None) => (Some((project, seat)), None),
        (Some(project), None, None) => {
            match runtime
                .provision_project_lead(project, Some((context.run.run, context.run.owner)))
                .await
            {
                Ok(provision) => {
                    let Some(seat) = provision.designation.seat else {
                        return tool_error(
                            "unknown_recipient",
                            "The project's lead is unavailable.",
                        );
                    };
                    (Some((project, seat)), None)
                }
                Err(RuntimeError::Store(RuntimeStoreFailure(
                    StoreError::Team(hull_store::TeamErrorKind::ProjectLead(
                        hull_store::ProjectLeadErrorKind::Unavailable,
                    ))
                    | StoreError::Project(hull_store::ProjectErrorKind::NotFound),
                ))) => {
                    return tool_error("unknown_recipient", "The project's lead is unavailable.");
                }
                Err(_) => return tool_error("send_failed", "The message was not saved."),
            }
        }
        (Some(project), None, Some(to)) if !to.trim().is_empty() => (None, Some(project)),
        (None, None, Some(to)) if !to.trim().is_empty() => (None, None),
        _ => {
            return tool_error(
                "invalid_message",
                "Provide `to`, `project_id` alone for its lead, or `project_id` with either `to` or `seat_id`.",
            );
        }
    };
    let to = arguments
        .to
        .as_deref()
        .unwrap_or(if arguments.seat_id.is_some() {
            "the selected seat"
        } else {
            "the project lead"
        });
    if name_project.is_none()
        && context.run.owner == runtime.hull_seat_id()
        && to.trim().eq_ignore_ascii_case("hull")
    {
        return tool_error("unknown_recipient", "Hull cannot send itself a message.");
    }
    match runtime
        .send_seat_message(SendSeatMessageInput {
            project,
            from_seat: context.run.owner,
            to,
            target,
            name_project,
            content: (arguments.text, None),
            run: Some(context.run.run),
            origin: context.run.task().map(|task| (task, context.run.owner)),
            settles_request: None,
        })
        .await
    {
        Ok(Some((seat, work))) => {
            let recipient = if arguments.seat_id.is_some() {
                match runtime
                    .sender_label(arguments.project_id.or(project), seat)
                    .await
                {
                    Ok((_, name)) => name,
                    Err(error) => {
                        tracing::warn!(%error, "could not read message recipient name");
                        to.to_owned()
                    }
                }
            } else {
                to.to_owned()
            };
            let reply = if project.is_none() {
                "The lead can reply in this chat. "
            } else {
                ""
            };
            crate::tools::tool_success(
                serde_json::json!({
                    "recipient": recipient,
                    "seat": seat,
                    "project": work.map(|(project, _)| project),
                    "task": work.map(|(_, task)| task),
                    "message": format!("Message accepted for delivery. {reply}Do not resend while waiting for a reply."),
                })
                .to_string(),
            )
        }
        Ok(None) => tool_error(
            "unknown_recipient",
            format!("No unique recipient matches `{to}`."),
        ),
        Err(SendMessageFailure::Failed) => tool_error(
            "send_failed",
            "Message sending did not complete. Do not automatically resend.",
        ),
        Err(SendMessageFailure::SelfTarget) => {
            tool_error("self_message", "A seat cannot send a message to itself.")
        }
    }
}

/// Starts an automatic reply, whose delivery never sends an automatic reply back.
const REPLY: &str = "Reply to your message";

/// A finished run whose final answer goes back to the seat whose message started the work.
pub(crate) struct FinalAnswer {
    pub run: RunId,
    pub project: ProjectId,
    pub task: TaskId,
    pub seat: SeatId,
}

/// Names the request an automatic reply answers, so a sender with several outstanding
/// delegations can tell which one came back.
fn reply_text(task: TaskId, request: &str, answer: &str) -> String {
    let mut excerpt: String = request.trim().chars().take(80).collect();
    if excerpt.len() < request.trim().len() {
        excerpt.push_str("...");
    }
    format!("{REPLY} (work {task}, {excerpt:?}):\n\n{answer}")
}

/// Names the sender so the receiver can act on the message and reply with `send_message`.
fn framed_text(sender: &str, text: &str) -> String {
    format!("Message from {sender}:\n\n{text}")
}

/// Tells the requester that the work it asked for failed, so it can report the blocker or act on
/// the saved progress.
fn failure_text(error: Option<&str>) -> String {
    let reason = error.unwrap_or("no reason was recorded");
    format!(
        "The work failed before it finished: {reason}. Its completed actions are kept and it will not retry by itself."
    )
}

/// Whether the run delivered a message to `requester`, and whether it passed work to a project
/// seat, whose answer comes back and continues the request. A message to Hull chat does neither.
fn deliveries(records: &[hull_core::TranscriptRecord], requester: SeatId) -> (bool, bool) {
    let calls: std::collections::HashSet<_> = records
        .iter()
        .flat_map(|record| record.message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call) if call.name() == "send_message" => Some(call.id()),
            _ => None,
        })
        .collect();
    let (mut replied, mut delegated) = (false, false);
    for block in records.iter().flat_map(|record| record.message.content()) {
        let ContentBlock::ToolResult(result) = block else {
            continue;
        };
        let ToolOutcome::Success { content } = result.outcome() else {
            continue;
        };
        if !calls.contains(&result.call_id()) {
            continue;
        }
        for block in content {
            let ContentBlock::Text { text } = block else {
                continue;
            };
            let sent: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
            if sent["seat"].as_str() == Some(requester.to_string().as_str()) {
                replied = true;
            } else if !sent["task"].is_null() {
                delegated = true;
            }
        }
    }
    (replied, delegated)
}

/// The run's final answer, or its completed work's result when it ended without one. None when
/// the run is waiting for the user's answer.
fn final_answer(records: &[hull_core::TranscriptRecord]) -> Option<String> {
    let mut calls = std::collections::HashMap::new();
    let mut completed = None;
    for block in records.iter().flat_map(|record| record.message.content()) {
        match block {
            ContentBlock::ToolCall(call) => {
                calls.insert(call.id(), call);
            }
            ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Success { .. }) =>
            {
                match calls.get(&result.call_id()) {
                    Some(call) if call.name() == "project.ask_user" => return None,
                    Some(call) if call.name() == "project.complete_work" => {
                        completed = call.arguments()["result"].as_str();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let Some(last) = records
        .iter()
        .rev()
        .find(|record| record.message.role() == Role::Assistant)
    else {
        return completed.map(str::to_owned);
    };
    let text = last
        .message
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    if text.trim().is_empty() {
        completed.map(str::to_owned)
    } else {
        Some(text)
    }
}

impl Runtime {
    /// Saves a message for the seat named `to` and starts its delivery in the background.
    /// Returns `None` when `to` is not exactly one seat the sender can reach: a seat in the
    /// sender's project (or "hull"), or, for the Hull lead, a project's lead.
    pub(crate) async fn send_seat_message(
        &self,
        input: SendSeatMessageInput<'_>,
    ) -> Result<Option<(SeatId, Option<(ProjectId, TaskId)>)>, SendMessageFailure> {
        let SendSeatMessageInput {
            project,
            from_seat,
            to,
            target,
            name_project,
            content: (text, display_text),
            run,
            origin,
            settles_request,
        } = input;
        // People already see the sender's label, so they read the message without its frame.
        let display_text = Some(display_text.unwrap_or_else(|| text.clone()));
        let mut expected_name = None;
        let recipient = if let Some((project, seat)) = target {
            Some((Some(project), seat))
        } else {
            match name_project.or(project) {
                _ if name_project.is_none() && to.trim().eq_ignore_ascii_case("hull") => {
                    Some((None, self.hull_seat_id()))
                }
                Some(project) => {
                    // The write transaction revalidates this name before creating work.
                    let name = to.trim().to_owned();
                    let lookup_name = name.clone();
                    let seat = self
                        .store_call(move |store| store.unique_project_seat(project, &lookup_name))
                        .await?;
                    expected_name = Some(name);
                    seat.map(|seat| (Some(project), seat))
                }
                None => self
                    .project_lead_named(to, run.map(|run| (run, from_seat)))
                    .await?
                    .map(|(project, seat)| (Some(project), seat)),
            }
        };
        let Some((project, seat)) = recipient else {
            return Ok(None);
        };
        if seat == from_seat {
            return Err(SendMessageFailure::SelfTarget);
        }
        if expected_name.is_some() && run.is_none() {
            return Err(SendMessageFailure::Failed);
        }
        let sender_run = run.map(|run| (run, expected_name));
        let work = self
            .queue_seat_message(
                (project, seat),
                from_seat,
                (text, display_text),
                sender_run,
                origin,
                settles_request,
            )
            .await?;
        Ok(Some((seat, work)))
    }

    /// Saves a message for a seat, in a project or Hull chat, and starts its delivery. A
    /// `sender_run` makes the save fail unless that run still owns the sender's project.
    ///
    /// The message's task serves the open request `origin` names: the sender's own for a
    /// message it sends, so a delegated request stays open until its result comes back, and the
    /// requester's for an automatic reply, so the result continues the request it answers. A
    /// message a seat sends its requester itself, such as a question, stays its own request.
    pub(crate) async fn queue_seat_message(
        &self,
        (project, seat): (Option<ProjectId>, SeatId),
        from_seat: SeatId,
        (text, display_text): (String, Option<String>),
        sender_run: Option<(RunId, Option<String>)>,
        origin: Option<(TaskId, SeatId)>,
        settles_request: Option<TaskId>,
    ) -> Result<Option<(ProjectId, TaskId)>, SendMessageFailure> {
        let text = text + &self.worktree_note(from_seat).await?;
        let message = PendingMessage {
            id: MessageId::new(),
            seat,
            work: project.map(|project| (project, TaskId::new())),
            from_seat,
            text,
            display_text,
            created_at: Timestamp::now(),
        };
        let work = if let Some((project, _)) = message.work {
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
            message_work(&message, framed)?
        } else {
            None
        };
        let hull = self.hull_seat_id();
        let stored = message.clone();
        let inserted = self
            .store_change(project, None, move |store| {
                let request = match origin {
                    Some((task, owner)) => store.open_request(task, owner)?,
                    None => None,
                };
                let origin = request.as_ref().map(|request| request.0);
                // A seat may question another seat, but a direct reply to Hull settles its work.
                let settles_request = settles_request.or_else(|| {
                    request
                        .filter(|(_, requester, _)| seat == hull && *requester == hull)
                        .map(|(task, _, _)| task)
                });
                let work = work.as_ref().map(|work| (work, origin));
                if let (Some((run, expected_name)), Some(request)) = (&sender_run, settles_request)
                {
                    store.insert_final_reply_message_for_run(
                        &stored,
                        work,
                        (*run, expected_name.as_deref()),
                        request,
                    )
                } else if let Some((run, expected_name)) = &sender_run {
                    store
                        .insert_pending_message_for_run(
                            &stored,
                            work,
                            (*run, expected_name.as_deref()),
                        )
                        .map(|_| true)
                } else if let Some(request) = settles_request {
                    store.insert_final_reply_message(&stored, work, request)
                } else {
                    store.insert_pending_message(&stored, work).map(|_| true)
                }
            })
            .await
            .map_err(SendMessageFailure::from)?;
        if !inserted {
            return Ok(None);
        }
        let work = message.work;
        self.spawn_delivery(message);
        Ok(work)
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
                    if project.is_none() {
                        crate::ask_user::route_waiting_away_questions(&runtime).await;
                    }
                }
                Err(error) => tracing::warn!(%error, "pending messages could not be read"),
            }
        });
    }

    pub(crate) fn spawn_delivery(&self, message: PendingMessage) {
        let runtime = self.clone();
        tokio::spawn(async move {
            match runtime.deliver_pending_message(message).await {
                Ok(()) => crate::ask_user::route_waiting_away_questions(&runtime).await,
                Err(error) => tracing::warn!(%error, "message delivery did not complete"),
            }
        });
    }

    async fn deliver_pending_message(&self, message: PendingMessage) -> Result<(), RuntimeError> {
        let (id, seat, work, from_seat) =
            (message.id, message.seat, message.work, message.from_seat);
        let initial_message = if let Some((project, task)) = work {
            // A missing or invalid saved input fails delivery and leaves the saved data intact.
            let input = self.task_input(project, task).await?;
            match input.as_slice() {
                [message] if message.id() == id && message.role() == Role::User => message.clone(),
                _ => return Err(RuntimeError::InvalidWorkExecutionInput),
            }
        } else {
            let (sender, label) = self.sender_label(None, from_seat).await?;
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
            seat,
            message: initial_message,
            execution,
        };
        let finished = self.wait_for_handoff(input, message).await;
        if let Some((project, task)) = work {
            self.send_final_answer(FinalAnswer {
                run,
                project,
                task,
                seat,
            })
            .await;
        }
        finished
    }

    /// Sends a finished run's final answer, or the reason it failed, to whoever sent the request
    /// it serves, so the sender hears back even when the seat did not call `send_message`. A
    /// reply to work the seat passed on answers the request the seat was asked, once.
    pub(crate) async fn send_final_answer(&self, answer: FinalAnswer) {
        let FinalAnswer {
            run,
            project,
            task,
            seat,
        } = answer;
        let read = self
            .store_call(move |store| {
                let Some(record) = store.run_record(Some(project), run)? else {
                    return Ok(None);
                };
                let Some((request_task, to, request)) = store.open_request(task, seat)? else {
                    return Ok(None);
                };
                Ok(Some((
                    record,
                    (request_task, to, request),
                    store.transcripts_for_run(run)?,
                )))
            })
            .await;
        let (record, (task, to, request), records) = match read {
            Ok(Some(read)) => read,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(%error, "final answer could not be read");
                return;
            }
        };
        // A reply is never answered automatically, and a seat's own wake has no one to answer.
        if request.starts_with(REPLY) || to == seat {
            return;
        }
        // A seat that answered its requester itself is done. One that passed the work on keeps
        // the request open until that result comes back. Interrupted and cancelled runs stay
        // stopped: the user or a restart ended them.
        let (replied, delegated) = deliveries(&records, to);
        let answer = match record.state {
            _ if replied => None,
            RunState::Completed if !delegated => final_answer(&records),
            RunState::Failed => Some(failure_text(record.error.as_deref())),
            _ => None,
        };
        let Some(answer) = answer else { return };
        let target = if to == self.hull_seat_id() {
            None
        } else {
            match self.store_call(move |store| store.seat_project(to)).await {
                Ok(Some(sender_project)) => Some((sender_project, to)),
                Ok(None) => {
                    tracing::warn!(%to, "final answer has no recipient: the sender left its project");
                    return;
                }
                Err(error) => {
                    tracing::warn!(%error, "final answer recipient could not be read");
                    return;
                }
            }
        };
        let sent = self
            .send_seat_message(SendSeatMessageInput {
                project: Some(project),
                from_seat: seat,
                to: "hull",
                target,
                name_project: None,
                content: (reply_text(task, &request, &answer), Some(answer)),
                run: None,
                origin: Some((task, to)),
                settles_request: Some(task),
            })
            .await;
        if !matches!(sent, Ok(Some(_))) {
            tracing::warn!(?sent, "final answer was not sent");
        }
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

    /// Where a seat with its own Git worktree did its work, appended to everything it sends so
    /// every handoff names the branch and folder.
    async fn worktree_note(&self, from_seat: SeatId) -> Result<String, RuntimeError> {
        let worktree = self
            .store_call(move |store| {
                Ok(match store.seat_project(from_seat)? {
                    Some(project) => store.seat_working_directory(project, from_seat)?.checkout,
                    None => None,
                })
            })
            .await?;
        let Some(worktree) = worktree else {
            return Ok(String::new());
        };
        let branch = crate::seat_checkout::current_branch(&worktree)
            .await
            .map_or_else(
                || "a detached HEAD".to_owned(),
                |branch| format!("branch {branch}"),
            );
        Ok(format!(
            "\n\n(Sent from my own Git worktree: working on {branch} in {})",
            worktree.display()
        ))
    }

    /// Starts the seat's turn and waits until its request completes.
    async fn wait_for_handoff(
        &self,
        input: DeliverSeatMessageInput,
        pending_message: PendingMessage,
    ) -> Result<(), RuntimeError> {
        self.send_to_seat(input, Some(pending_message), None)
            .await?
            .wait_for_completion()
            .await
    }
}

/// The task that receives a message, created together with the saved message and starting from
/// its framed text. The Hull lead has no tasks.
fn message_work(
    message: &PendingMessage,
    framed: Message,
) -> Result<Option<CreateWorkInput>, RuntimeError> {
    let Some((project, task)) = message.work else {
        return Ok(None);
    };
    Ok(Some(CreateWorkInput {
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
        input: vec![framed],
    }))
}

impl Runtime {
    /// The Hull lead has no saved model selection, so it runs on the host's default route.
    pub(crate) fn hull_lead_execution(
        &self,
        run: RunId,
    ) -> Result<SeatMessageExecution, RuntimeError> {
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
