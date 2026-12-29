use super::{ToolRegistration, schema, tool_error};
use crate::PromptId;
use crate::project_shell::Commands;
use crate::runtime_error::{RuntimeStoreErrorKind, RuntimeStoreFailure};
use crate::{
    ContentBlock, DeliverSeatMessageInput, Runtime, RuntimeError, SeatMessageExecution,
    ToolExecutionContext,
};
use hull_core::CreateWorkInput;
use hull_core::{
    Message, MessageId, MissionId, ProjectId, Role, RunContext, RunId, Scope, SeatId, TaskId,
    Timestamp, ToolCall, ToolOutcome, ToolSchema,
};
use hull_store::{PendingMessage, StoreError};
use serde::Deserialize;

#[derive(Debug, PartialEq)]
pub(crate) enum SendMessageFailure {
    Failed,
    UnknownProject,
    UnknownSeat,
    SelfTarget,
    /// The mission is not one of the recipient's project.
    Scope,
    /// The recipient's answer is waiting for the sender, which may be asking for it again.
    ReplyWaiting,
    /// Several requests share the turn and the message names none it is for.
    Unattributed(ToolOutcome),
    /// `adds_to` names no open assignment from this sender to this recipient.
    AssignmentClosed,
}

impl From<RuntimeError> for SendMessageFailure {
    fn from(error: RuntimeError) -> Self {
        match error {
            RuntimeError::Store(failure)
                if failure.direct_kind() == RuntimeStoreErrorKind::ProjectNotFound =>
            {
                Self::UnknownProject
            }
            _ => Self::Failed,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendMessageArguments {
    to: Option<String>,
    project_id: Option<ProjectId>,
    mission_id: Option<MissionId>,
    text: String,
    #[serde(default)]
    wait_for_reply: bool,
    #[serde(default)]
    interrupt: bool,
    /// False asks even whoever the sender is answering for work or an answer.
    no_reply: Option<bool>,
    on_behalf_of: Option<String>,
    adds_to: Option<TaskId>,
}

/// Keeps a recipient from handing the same work back to itself.
const ASSIGNMENT: &str =
    "The sender has delegated this work to you, so do not delegate it to yourself.";

/// The request a turn's message or command is for, when it is not the turn's own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Serves {
    /// A request that joined the turn.
    Request(TaskId),
    /// The user's, in a turn whose own request is a teammate's.
    User,
}

pub(crate) struct SendSeatMessageInput<'a> {
    pub project: Option<ProjectId>,
    pub from_seat: SeatId,
    pub to: &'a str,
    pub target: Option<(ProjectId, SeatId)>,
    pub name_project: Option<ProjectId>,
    pub content: (String, Option<String>),
    /// The sender's run and, when the work is not for the turn's own request, which it is for.
    pub run: Option<(RunId, Result<Option<Serves>, ToolOutcome>)>,
    /// The sender said it wants work or an answer, even from whoever it is answering.
    pub asks: bool,
    /// An existing mission the recipient's task belongs to.
    pub mission: Option<MissionId>,
    pub settles: Settle,
}

/// Whether a message answers the request its sender was asked. Only one answer settles a request.
pub(crate) enum Settle {
    /// An ordinary message, which asks its recipient for an answer. The sender's own final answer
    /// still goes back automatically.
    No,
    /// A change to an assignment the recipient still owes, which stays one request with one answer.
    Addition(TaskId),
    /// Information the recipient reads but owes no answer to, so nothing comes back.
    Inform,
    /// Save an urgent instruction before stopping the recipient's current turn.
    Interrupt(Answer),
    /// The automatic answer to these requests, continuing the sender's existing work.
    Request {
        requests: Vec<TaskId>,
        resumes: Option<(ProjectId, TaskId)>,
    },
}

/// Whether the recipient of an interrupt owes its sender an answer.
pub(crate) enum Answer {
    Owed,
    NotOwed,
}

pub(crate) fn tool_schema() -> ToolSchema {
    schema(
        "send_message",
        serde_json::json!({
            "type": "object",
            "description": "Send a task, decision, blocker or new evidence. Whoever you are answering only reads what you send, unless you set no_reply false, wait_for_reply or mission_id. Start work without announcing readiness, acknowledging instructions or relaying status. Your final answer goes back automatically. Do not send the result as a progress update first. A delivered result needs no acknowledgement unless it adds a decision, question, evidence or assignment. Your own chat is not visible to the requester: send a requested progress update to Hull with `to: \"Hull\"`. Hull only reads it; your final answer is what it answers. For a project's designated lead, give project_id alone; it is created if not yet initialized. For one of its seats, add to.",
            "properties": {
                "to": {"type": "string", "description": "With project_id, the exact seat name there. From a project, `to` alone names a local teammate or Hull; use `project_id` alone for a project's lead."},
                "project_id": {"type": "string", "description": "Target project ID."},
                "mission_id": {"type": "string", "description": "An existing mission of the recipient's project this assignment belongs to. Omit for ordinary work."},
                "text": {"type": "string", "description": "Give the worker only their task. Keep any request to delegate to that same worker, including a quoted full user request, in your own turn. Preserve the worker's exact procedure and reply instructions. Exclude your own checks and other workers’ instructions. For updates or answers, give the message itself."},
                "interrupt": {"type": "boolean", "description": "A working recipient reads every message at its next model call, so leave this out. Set true only to stop obsolete work at once. This cancels the recipient’s active turn and runs this message next. Do not use for routine updates or final answers."},
                "no_reply": {"type": "boolean", "description": "Set true to send an FYI the recipient reads but does no work for. Omitted, a message is an assignment or question that expects an answer, except to whoever you are answering, who gets an FYI: set false to ask them for work or an answer."},
                "on_behalf_of": {"type": "string", "description": "Whose request this work is for: the sender's name, `user`, or the work ID when one sender has several. Needed only when several requests share your turn; that one then waits for the result."},
                "wait_for_reply": {"type": "boolean", "description": "Set true when only the assignment's reply remains before your report. Messages to Hull never wait."},
                "adds_to": {"type": "string", "description": "The `task` an earlier send_message to this recipient returned, when this message changes or adds to that assignment and its answer has not reached you. It stays one assignment with one answer. Omit for separate work."},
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
        Self::project_tool(project, tool_schema())
    }
}

fn unknown_project() -> ToolOutcome {
    tool_error(
        "unknown_project",
        "`project_id` does not name a project. For a seat in your own project, omit it and use `to`. Otherwise copy the exact ID from list_projects.",
    )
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
    let arguments: SendMessageArguments = match serde_path_to_error::deserialize(call.arguments()) {
        Ok(arguments) => arguments,
        Err(error) => {
            // Only return known field names. The decoder error can contain private input.
            let hint = match error.path().to_string().as_str() {
                "project_id" => "Use the exact `project_id` from list_projects.",
                "mission_id" => "Use a valid `mission_id`.",
                "adds_to" => "`adds_to` takes the `task` an earlier send_message returned.",
                _ => "Supply `text` as a string and check the send_message arguments.",
            };
            return tool_error("invalid_message", hint);
        }
    };
    if arguments.text.trim().is_empty() {
        return tool_error("invalid_message", "`text` must not be empty.");
    }
    if arguments.interrupt
        && arguments.project_id.is_none()
        && arguments
            .to
            .as_deref()
            .is_some_and(|to| to.trim().eq_ignore_ascii_case("hull"))
    {
        return tool_error(
            "invalid_message",
            "Interrupt is for urgent instructions to project seats only.",
        );
    }
    let no_reply = arguments.no_reply == Some(true);
    if no_reply && arguments.wait_for_reply {
        return tool_error(
            "invalid_message",
            "no_reply cannot be combined with wait_for_reply.",
        );
    }
    if arguments.adds_to.is_some()
        && (no_reply || arguments.interrupt || arguments.mission_id.is_some())
    {
        return tool_error(
            "invalid_message",
            "Send `adds_to` without no_reply, interrupt or mission_id.",
        );
    }
    let project = context.run.project();
    let (target, name_project) = match (arguments.project_id, arguments.to.as_deref()) {
        (Some(project), None) => {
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
                Err(RuntimeError::Store(RuntimeStoreFailure(StoreError::Team(
                    hull_store::TeamErrorKind::ProjectLead(
                        hull_store::ProjectLeadErrorKind::Unavailable,
                    ),
                )))) => {
                    return tool_error("unknown_recipient", "The project's lead is unavailable.");
                }
                Err(RuntimeError::Store(RuntimeStoreFailure(StoreError::Project(
                    hull_store::ProjectErrorKind::NotFound,
                )))) => return unknown_project(),
                Err(_) => return tool_error("send_failed", "The message was not saved."),
            }
        }
        (Some(project), Some(to)) if !to.trim().is_empty() => (None, Some(project)),
        (None, Some(to)) if !to.trim().is_empty() => (None, None),
        _ => {
            return tool_error(
                "invalid_message",
                "Provide `to`, `project_id` alone for its lead, or `project_id` with `to`.",
            );
        }
    };
    let to = arguments.to.as_deref().unwrap_or("the project lead");
    if name_project.is_none()
        && context.run.owner == runtime.hull_seat_id()
        && to.trim().eq_ignore_ascii_case("hull")
    {
        return tool_error("unknown_recipient", "Hull cannot send itself a message.");
    }
    let to_hull =
        target.is_none() && name_project.is_none() && to.trim().eq_ignore_ascii_case("hull");
    // A refusal waits until the message is known to start work: a note needs no attribution.
    let mut serves = Ok(None);
    // Only a project seat's turn is joined by other senders' requests.
    if project.is_some()
        && !no_reply
        && !to_hull
        && (arguments.adds_to.is_none() || arguments.wait_for_reply)
    {
        serves = runtime
            .served_request(&context.run, arguments.on_behalf_of.as_deref())
            .await;
    }
    match runtime
        .send_seat_message(SendSeatMessageInput {
            project,
            from_seat: context.run.owner,
            to,
            target,
            name_project,
            content: (arguments.text, None),
            run: Some((context.run.run, serves.clone())),
            mission: arguments.mission_id,
            asks: arguments.wait_for_reply || arguments.no_reply == Some(false),
            settles: match (arguments.interrupt, no_reply, arguments.adds_to) {
                (true, true, _) => Settle::Interrupt(Answer::NotOwed),
                (true, false, _) => Settle::Interrupt(Answer::Owed),
                (false, true, _) => Settle::Inform,
                (false, false, Some(task)) => Settle::Addition(task),
                (false, false, None) => Settle::No,
            },
        })
        .await
    {
        Ok(Some((recipient_project, seat, work, only_read))) => {
            // The turn still owes its own request an answer when the work is for one that joined.
            let wait_for_reply =
                arguments.wait_for_reply && work.is_some() && matches!(serves, Ok(None));
            if work.filter(|_| !no_reply).is_some() {
                context.effect.get_or_init(|| super::TurnEffect::Assigned {
                    wait: wait_for_reply,
                });
            }
            let recipient = to.to_owned();
            let reply = match work {
                _ if only_read => format!(
                    "{recipient} reads it without answering. Your final answer still reaches {recipient} by itself, so put your complete result there.{}",
                    if recipient.eq_ignore_ascii_case("hull") {
                        ""
                    } else {
                        " To ask them for work or an answer instead, send it with no_reply false."
                    }
                ),
                _ if no_reply => "No answer will come back.".to_owned(),
                // Said at the point of use: models otherwise sleep for the answer, or send a
                // change as a second assignment.
                Some((_, task)) => format!(
                    "The reply reaches you by itself: when nothing else needs doing, end your turn, and never sleep or poll to wait for it. Do not resend. To change or add to this assignment before then, set adds_to to {task}."
                ),
                // A message to Hull creates no assignment, so no answer is owed.
                None => format!(
                    "{recipient} can reply in this chat. Do not resend while waiting for a reply."
                ),
            };
            crate::tools::tool_success(
                serde_json::json!({
                    "recipient": recipient,
                    "seat": seat,
                    "project": recipient_project,
                    "task": work.map(|(_, task)| task),
                    "wait_for_reply": wait_for_reply,
                    "message": format!("Message accepted for delivery to {recipient}. Only this is confirmed: until a reply or a status check shows it, you do not know whether {recipient} or its team has read, started, finished or skipped the work. {reply}"),
                })
                .to_string(),
            )
        }
        Ok(None) => tool_error(
            "unknown_recipient",
            format!(
                "No unique recipient matches `{to}`. `to` alone names a teammate in your own project, or Hull. For another project's lead, send its `project_id` from list_projects alone, without `to`."
            ),
        ),
        Err(SendMessageFailure::Unattributed(refused)) => refused,
        Err(SendMessageFailure::UnknownProject) => unknown_project(),
        Err(SendMessageFailure::UnknownSeat | SendMessageFailure::Failed) => tool_error(
            "send_failed",
            "Message sending did not complete. Do not automatically resend.",
        ),
        Err(SendMessageFailure::SelfTarget) => {
            tool_error("self_message", "A seat cannot send a message to itself.")
        }
        Err(SendMessageFailure::Scope) => tool_error(
            "invalid_scope",
            "`mission_id` must name an existing mission of the recipient's project.",
        ),
        Err(SendMessageFailure::AssignmentClosed) => tool_error(
            "assignment_closed",
            format!(
                "Nothing was sent: `adds_to` names no open assignment you sent {to}. Send it without adds_to as new work."
            ),
        ),
        Err(SendMessageFailure::ReplyWaiting) => tool_error(
            "reply_waiting",
            format!(
                "Nothing was sent: {to} has answered you and you have not read it yet. It reaches you next. Send again only for what that answer does not cover."
            ),
        ),
    }
}

/// One answer to one sender, and the requests it settles.
struct FinalReply {
    /// The project of the seat that answers.
    project: ProjectId,
    from: SeatId,
    to: SeatId,
    /// The requester's own work the answer resumes.
    resumes: Option<(ProjectId, TaskId)>,
    answer: String,
    requests: Vec<(TaskId, String)>,
    /// One turn's answer settles every request it served; a reader is told when it covers more
    /// than what this message names.
    settled_together: u32,
}

fn excerpt(request: &str) -> String {
    let request = request.trim();
    let mut excerpt: String = request.chars().take(80).collect();
    if excerpt.len() < request.len() {
        excerpt.push_str("...");
    }
    excerpt
}

/// Names the requests an automatic reply answers, so a sender with several outstanding
/// delegations can tell which one came back.
fn reply_text(requests: &[(TaskId, String)], answer: &str, shared: bool, guidance: &str) -> String {
    let names = requests
        .iter()
        .map(|(task, request)| format!("work {task}, {:?}", excerpt(request)))
        .collect::<Vec<_>>();
    let plural = if names.len() == 1 { "" } else { "s" };
    // The shipped sentence follows the count; an edit is sent as written.
    let guidance = guidance.replacen("your request.", &format!("your request{plural}."), 1);
    let shared = if shared {
        "\n\nThis one answer also went to other requests from the same turn, so parts of it may not be about yours."
    } else {
        ""
    };
    format!(
        "Reply to your message{plural} ({}). The whole answer, as sent, is between the reply tags:\n\n<reply>\n{answer}\n</reply>{shared}\n\nHull guidance (not teammate text):\n{guidance}",
        names.join("; ")
    )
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
    ) -> Result<
        Option<(Option<ProjectId>, SeatId, Option<(ProjectId, TaskId)>, bool)>,
        SendMessageFailure,
    > {
        let SendSeatMessageInput {
            project,
            from_seat,
            to,
            target,
            name_project,
            content: (text, display_text),
            run,
            asks,
            mission,
            mut settles,
        } = input;
        // People already see the sender's label, so they read the message without its frame.
        let display_text = Some(display_text.unwrap_or_else(|| text.clone()));
        let mut expected_name = None;
        let recipient = if let Some((project, seat)) = target {
            // A wrong ID, such as a seat's own, must not read as an uncertain delivery.
            self.store_call(move |store| store.project_root(project))
                .await?;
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
                    .project_lead_named(to, run.as_ref().map(|(run, _)| (*run, from_seat)))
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
        let scope = if let Some(mission) = mission {
            let project = project.ok_or(SendMessageFailure::Scope)?;
            let resolved = self
                .store_call(move |store| store.delegation_scope(project, mission))
                .await?;
            Some(resolved.ok_or(SendMessageFailure::Scope)?)
        } else {
            None
        };
        // Whoever a seat is still answering gets that answer by itself, so anything else it sends
        // them is only read: treating a progress note as work had them owe a reply to it.
        let to_hull = seat == self.hull_seat_id();
        let only_read = mission.is_none()
            && (to_hull || !asks)
            && matches!(settles, Settle::No | Settle::Interrupt(Answer::Owed))
            && self
                .store_call(move |store| store.serving(from_seat, seat))
                .await?;
        if only_read {
            settles = match settles {
                Settle::Interrupt(_) => Settle::Interrupt(Answer::NotOwed),
                _ => Settle::Inform,
            };
        }
        let sender_run = match run {
            Some((run, serves)) => {
                let serves = if only_read {
                    None
                } else {
                    serves.map_err(SendMessageFailure::Unattributed)?
                };
                Some((run, expected_name, serves))
            }
            None => None,
        };
        let work = self
            .queue_seat_message(
                (project, seat),
                from_seat,
                (text, display_text),
                sender_run,
                scope,
                settles,
            )
            .await?;
        Ok(Some((project, seat, work, only_read)))
    }

    /// Saves a message for a seat, in a project or Hull chat, and starts its delivery. A
    /// `sender_run` makes the save fail unless that run still owns the sender's project.
    ///
    /// The message's task serves the request `sender_run` names, or else the one the sender's turn
    /// was started for, which stays open until the result comes back. An answer resumes the work its
    /// reader's request was made for.
    pub(crate) async fn queue_seat_message(
        &self,
        (project, seat): (Option<ProjectId>, SeatId),
        from_seat: SeatId,
        (text, display_text): (String, Option<String>),
        sender_run: Option<(RunId, Option<String>, Option<Serves>)>,
        scope: Option<MissionId>,
        settles: Settle,
    ) -> Result<Option<(ProjectId, TaskId)>, SendMessageFailure> {
        // Opening a project drains its saved messages. Do that before saving this one.
        if let Some(project) = project {
            self.prepare_seat_project(project).await?;
        }
        let mut text = text + &self.worktree_note(from_seat).await?;
        if let Settle::Addition(task) = &settles {
            text.push_str(&format!("\n\n(This adds to work {task}, which you already have from me. One answer covers both, and only your next final answer is sent: make it whole, including anything you wrote before reading this. Keep what you already passed on and send a teammate only what changed.)"));
        }
        let continuation = match &settles {
            Settle::Addition(task) => {
                Some((project.ok_or(SendMessageFailure::AssignmentClosed)?, *task))
            }
            Settle::Request { resumes, .. } if project.is_some() => *resumes,
            _ => None,
        };
        let creates_work =
            project.is_some() && matches!(settles, Settle::No | Settle::Interrupt(Answer::Owed));
        let is_notice = matches!(settles, Settle::Inform)
            || matches!(settles, Settle::Interrupt(Answer::NotOwed))
            || (project.is_some()
                && matches!(settles, Settle::Request { .. })
                && continuation.is_none());
        let mut message = PendingMessage {
            id: MessageId::new(),
            seat,
            work: if creates_work {
                project.map(|project| (project, TaskId::new()))
            } else {
                continuation
            },
            from_seat,
            text,
            display_text,
            created_at: Timestamp::now(),
            user_message: None,
            context: None,
        };
        let work = if let Some((project, task)) = message.work.filter(|_| creates_work) {
            let outcome = message.text.clone();
            message.text.push_str("\n\n");
            message.text.push_str(ASSIGNMENT);
            // How to report comes with the assignment, so no reply is spent fetching it.
            message.text.push_str("\n\n");
            message
                .text
                .push_str(self.prompt_text(PromptId::Report).await?.trim_end());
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
            if let Some(context) = self.message_path_context(Some(project), seat).await {
                framed = framed.with_path_context(context);
            }
            Some(CreateWorkInput {
                task,
                scope: Scope::new(project, scope),
                title: hull_core::work::work_title(&outcome),
                outcome,
                done_condition: None,
                owner: seat,
                input: vec![framed],
            })
        } else {
            None
        };
        // A seat can switch turns while we wait for its model boundary. Bind to the
        // run still active at the save, never cancel a replacement after the save.
        let mut recipient;
        let boundary = loop {
            recipient = if matches!(settles, Settle::Interrupt(_)) {
                self.inner
                    .active
                    .lock()
                    .map_err(|_| SendMessageFailure::Failed)?
                    .iter()
                    .find(|(_, active)| active.owner == seat && active.project == project)
                    .map(|(run, active)| (*run, active.clone()))
            } else {
                None
            };
            let Some((run, active)) = &recipient else {
                break None;
            };
            let gate = active.steering_gate.lock().await;
            if self
                .inner
                .active
                .lock()
                .map_err(|_| SendMessageFailure::Failed)?
                .contains_key(run)
            {
                break Some(gate);
            }
        };
        let no_reply = matches!(settles, Settle::Inform | Settle::Interrupt(Answer::NotOwed));
        if is_notice
            && let (Some(project), Some((active_run, active)), Some(gate)) =
                (project, &recipient, &boundary)
            && **gate
        {
            let active_run = *active_run;
            let id = message.id;
            let queued = self
                .store_change(Some(project), None, move |store| {
                    store.insert_interrupt_notice(
                        &message,
                        project,
                        sender_run
                            .as_ref()
                            .map(|(run, name, _)| (*run, name.as_deref())),
                        active_run,
                    )?;
                    store
                        .pending_messages(Some(project))?
                        .into_iter()
                        .find(|pending| pending.id == id)
                        .ok_or(hull_store::StoreError::Run(
                            hull_store::RunErrorKind::InvalidTransition,
                        ))
                })
                .await?;
            let started = self.start_delivery(queued).await?;
            self.observe_delivery(started);
            let mut queues = self
                .inner
                .queued_seat_messages
                .lock()
                .map_err(|_| SendMessageFailure::Failed)?;
            if let Some(queue) = queues.get_mut(&(Some(project), seat))
                && let Some(index) = queue
                    .messages
                    .iter()
                    .position(|queued| queued.input.message.id() == id)
                && let Some(mut urgent) = queue.messages.remove(index)
            {
                urgent.urgent = true;
                queue.messages.push_front(urgent);
                active.cancellation.cancel();
            }
            return Ok(None);
        }
        if is_notice {
            let authority = sender_run.map(|(run, name, _)| (run, name));
            let settles = match settles {
                Settle::Request { requests, .. } => requests,
                _ => Vec::new(),
            };
            self.save_notice(project, message, authority, settles)
                .await?;
            return Ok(None);
        }
        let stored = message;
        let reject_reply_waiting = matches!(
            (&settles, &sender_run),
            (Settle::No | Settle::Addition(_), Some(_))
        );
        let adds = matches!(settles, Settle::Addition(_));
        let message = self
            .store_change(project, None, move |store| {
                let settles_requests = match &settles {
                    Settle::Request { requests, .. } => requests.clone(),
                    Settle::No | Settle::Addition(_) | Settle::Inform | Settle::Interrupt(_) => {
                        Vec::new()
                    }
                };
                // No request waits for a message that gets no reply.
                let serves = match &sender_run {
                    _ if no_reply => None,
                    Some((_, _, Some(Serves::Request(request)))) => Some(*request),
                    Some((run, _, None)) => store.transcript_run_context(*run)?.task(),
                    Some((_, _, Some(Serves::User))) | None => None,
                };
                let work = work.as_ref().map(|work| (work, serves));
                let inserted = if let Some((run, expected_name, _)) = &sender_run {
                    store.insert_pending_message_for_run(
                        &stored,
                        work,
                        (*run, expected_name.as_deref()),
                        reject_reply_waiting,
                    )
                } else if settles_requests.is_empty() {
                    store.insert_pending_message(&stored, work).map(|_| true)
                } else {
                    store.insert_final_reply_message(&stored, &settles_requests)
                }?;
                Ok(inserted.then_some(stored))
            })
            .await
            .map_err(|error| match error {
                RuntimeError::Store(failure)
                    if failure.direct_kind() == RuntimeStoreErrorKind::SeatNotFound =>
                {
                    SendMessageFailure::UnknownSeat
                }
                RuntimeError::Store(failure)
                    if adds && failure.direct_kind() == RuntimeStoreErrorKind::WorkNotFound =>
                {
                    SendMessageFailure::AssignmentClosed
                }
                other => other.into(),
            })?;
        let Some(message) = message else {
            if reject_reply_waiting {
                return Err(SendMessageFailure::ReplyWaiting);
            }
            return Ok(None);
        };
        let work = message.work;
        if let (Some((_, active)), Some(gate)) = (&recipient, boundary) {
            let id = message.id;
            let started = self.start_delivery(message).await?;
            self.observe_delivery(started);
            let mut queues = self
                .inner
                .queued_seat_messages
                .lock()
                .map_err(|_| SendMessageFailure::Failed)?;
            if let Some(queue) = queues.get_mut(&(project, seat))
                && let Some(index) = queue
                    .messages
                    .iter()
                    .position(|queued| queued.input.message.id() == id)
                && let Some(mut urgent) = queue.messages.remove(index)
            {
                // Preserve every waiting message and their relative order.
                urgent.urgent = true;
                queue.messages.push_front(urgent);
                if *gate {
                    active.cancellation.cancel();
                }
            }
        } else {
            self.spawn_delivery(message);
        }
        Ok(work)
    }

    /// Opens every project with undelivered messages or an answer owed to a requester, which
    /// delivers them, so work queued or finished before a restart reaches its seat without the
    /// user opening the project.
    ///
    /// # Errors
    /// Returns an error if the Store cannot list the projects.
    pub async fn open_projects_with_pending_messages(
        &self,
        data_dir: &std::path::Path,
    ) -> Result<(), RuntimeError> {
        let (mut projects, owed) = self
            .store_call(|store| {
                Ok((
                    store.projects_with_pending_messages()?,
                    store.owed_replies()?,
                ))
            })
            .await?;
        projects.extend(owed.iter().map(|owed| owed.project));
        let projects: std::collections::HashSet<_> = projects.into_iter().collect();
        let data_dir = data_dir.to_owned();
        for project in projects {
            let operation = self.begin_public_operation()?;
            let runtime = self.clone();
            let data_dir = data_dir.clone();
            tokio::spawn(async move {
                let _operation = operation;
                if let Err(error) = runtime
                    .register_host_project_context(&data_dir, project)
                    .await
                {
                    tracing::warn!(%project, %error, "project with pending messages could not be opened");
                    return;
                }
                runtime.deliver_saved_messages(Some(project)).await;
                runtime.send_owed_replies(Some(project)).await;
            });
        }
        let operation = self.begin_public_operation()?;
        let runtime = self.clone();
        tokio::spawn(async move {
            let _operation = operation;
            runtime.deliver_saved_messages(None).await;
            crate::ask_user::route_waiting_away_questions(&runtime).await;
        });
        Ok(())
    }

    /// Delivers every message of a project, or of Hull chat, that was saved but never handed to a
    /// seat's turn.
    pub(crate) fn deliver_pending_messages(&self, project: ProjectId) {
        let runtime = self.clone();
        tokio::spawn(async move { runtime.deliver_saved_messages(Some(project)).await });
    }

    /// Hands saved messages to their seats oldest first, so a seat reads them in the order they
    /// were sent. One already waiting in its seat's queue stays where it is.
    pub(crate) async fn deliver_saved_messages(&self, project: Option<ProjectId>) {
        let messages = match self
            .store_call(move |store| store.pending_messages(project))
            .await
        {
            Ok(messages) => messages,
            Err(error) => {
                tracing::warn!(%error, "pending messages could not be read");
                return;
            }
        };
        let mut messages = messages;
        // The user's messages start first; each sender's own order stays.
        messages.sort_by_key(|message| !message.typed_by_user());
        for message in messages {
            self.spawn_delivery(message);
        }
    }

    /// Starts saved messages that were waiting for a usable model, in every open project and
    /// Hull chat.
    pub(crate) fn deliver_messages_waiting_for_a_model(&self) {
        let projects: Vec<_> = self
            .inner
            .project_host_contexts
            .read()
            .map(|contexts| contexts.keys().copied().collect())
            .unwrap_or_default();
        let runtime = self.clone();
        tokio::spawn(async move {
            runtime.deliver_saved_messages(None).await;
            for project in projects {
                runtime.deliver_saved_messages(Some(project)).await;
            }
        });
    }

    /// Delivers a saved message in the background. A seat's messages start one at a time in the
    /// order they were handed over, so a slow load never lets a later correction arrive first.
    /// Other seats are not held back.
    pub(crate) fn spawn_delivery(&self, message: PendingMessage) {
        let seat = message.seat;
        {
            let Ok(mut deliveries) = self.inner.seat_deliveries.lock() else {
                tracing::warn!("seat deliveries are unavailable");
                return;
            };
            if let Some(waiting) = deliveries.get_mut(&seat) {
                waiting.push_back(message);
                return;
            }
            deliveries.insert(seat, std::collections::VecDeque::from([message]));
        }
        let runtime = self.clone();
        tokio::spawn(async move {
            loop {
                let next = {
                    let Ok(mut deliveries) = runtime.inner.seat_deliveries.lock() else {
                        return;
                    };
                    let next = deliveries
                        .get_mut(&seat)
                        .and_then(|waiting| waiting.pop_front());
                    if next.is_none() {
                        deliveries.remove(&seat);
                    }
                    next
                };
                let Some(message) = next else { return };
                match runtime.start_delivery(message).await {
                    Ok(started) => runtime.observe_delivery(started),
                    Err(RuntimeError::RunSteered) => (),
                    Err(error) => tracing::warn!(%error, "message delivery did not complete"),
                }
            }
        });
    }

    /// Hands a saved message to its seat: its turn starts, or the message waits behind the seat's
    /// current one.
    pub(crate) fn start_delivery(
        &self,
        message: PendingMessage,
    ) -> futures_util::future::BoxFuture<'_, Result<crate::RunHandle, RuntimeError>> {
        // A send_message tool can start another generation before the sender finishes.
        Box::pin(async move {
            let (id, seat, work, from_seat) =
                (message.id, message.seat, message.work, message.from_seat);
            let (initial_message, execution_work) = if let Some((project, task)) = work {
                let (scope, input) = self
                    .store_call(move |store| store.task_input_and_scope(project, task))
                    .await?;
                // A queued user follow-up has its own message, separate from the original task input.
                let initial = match (&message.user_message, input.as_deref()) {
                    (Some(user), _) => user.clone(),
                    (None, Some([saved])) if saved.id() == id && saved.role() == Role::User => {
                        saved.clone()
                    }
                    // A completed worker's answer resumes the requester's existing task. It is
                    // not that task's original input, so frame the durable reply at delivery.
                    (None, _) => {
                        self.store_call(move |store| store.pending_seat_message(project, id))
                            .await?
                    }
                };
                (initial, Some((scope, task)))
            } else if let Some(user) = &message.user_message {
                (user.clone(), None)
            } else {
                let (text, label) = self
                    .store_call(move |store| store.pending_hull_message(id, from_seat))
                    .await?;
                let mut framed = Message::new(id, Role::User, vec![ContentBlock::Text { text }])
                    .with_sender_label(label);
                if let Some(display) = &message.display_text {
                    framed = framed.with_display_text(display.clone());
                }
                (framed, None)
            };
            let run = RunId::new();
            let execution = SeatMessageExecution {
                run,
                work: execution_work,
                max_output_tokens: None,
            };
            let handle = self
                .send_saved_message(
                    DeliverSeatMessageInput {
                        steer_busy: false,
                        seat,
                        message: initial_message,
                        execution,
                    },
                    Some(message),
                )
                .await?;
            Ok(handle)
        })
    }

    pub(crate) fn observe_delivery(&self, started: crate::RunHandle) {
        let runtime = self.clone();
        tokio::spawn(async move { runtime.finish_delivery(started).await });
    }

    /// Waits for the delivered turn to finish.
    async fn finish_delivery(&self, handle: crate::RunHandle) {
        match handle.wait_for_completion().await {
            Ok(()) => crate::ask_user::route_waiting_away_questions(self).await,
            Err(RuntimeError::RunSteered | RuntimeError::RunNotActive) => (),
            Err(error) => tracing::warn!(%error, "message delivery did not complete"),
        }
    }

    /// Saves a notice and signals the recipient view to reread it.
    async fn save_notice(
        &self,
        project: Option<ProjectId>,
        message: PendingMessage,
        authority: Option<(RunId, Option<String>)>,
        settles: Vec<TaskId>,
    ) -> Result<(), RuntimeError> {
        let changes = self.inner.changes.clone();
        self.store_change(project, None, move |store| {
            let shown = store.insert_notice(
                &message,
                project,
                authority
                    .as_ref()
                    .map(|(run, name)| (*run, name.as_deref())),
                &settles,
            )?;
            if let Some(run) = shown {
                drop(changes.send(crate::RuntimeChange::Run(crate::RunChange {
                    project,
                    owner: message.seat,
                    run,
                    state: None,
                })));
            }
            Ok(())
        })
        .await
    }

    /// Sends each answer the store still owes, or those of `project`'s seats, so a sender hears
    /// back even when the seat did not call `send_message`. A reply to work the seat passed on
    /// answers the request the seat was asked, once.
    pub(crate) async fn send_owed_replies(&self, project: Option<ProjectId>) {
        let owed = match self.store_call(|store| store.owed_replies()).await {
            Ok(owed) => owed,
            Err(error) => {
                tracing::warn!(%error, "owed answers could not be read");
                return;
            }
        };
        let mut replies: Vec<FinalReply> = Vec::new();
        for owed in owed {
            if project.is_some_and(|project| project != owed.project) {
                continue;
            }
            // Requests answered alike for the same work of one sender share a message. Ones made
            // for different work are answered separately.
            let request = (owed.request, owed.text);
            match replies.iter_mut().find(|reply| {
                (reply.from, reply.to, reply.resumes) == (owed.from, owed.to, owed.resumes)
                    && reply.answer == owed.reply
            }) {
                Some(reply) => {
                    reply.requests.push(request);
                    reply.settled_together = reply.settled_together.max(owed.settled_together);
                }
                None => replies.push(FinalReply {
                    project: owed.project,
                    from: owed.from,
                    to: owed.to,
                    resumes: owed.resumes,
                    answer: owed.reply,
                    requests: vec![request],
                    settled_together: owed.settled_together,
                }),
            }
        }
        for reply in replies {
            self.send_final_reply(reply).await;
        }
    }

    /// Tells each seat a Stop took work or a command from, and whoever asked for a request it
    /// ended, that nothing more is coming. Call once the stop has settled. The notices start no
    /// turn.
    pub(crate) async fn tell_stopped(
        &self,
        project: Option<ProjectId>,
        open: Vec<TaskId>,
        command_owners: std::collections::BTreeSet<SeatId>,
        interrupted: std::collections::BTreeSet<SeatId>,
        commands: Commands,
    ) {
        let stopped = match self
            .store_call(move |store| store.stopped_requests(&open))
            .await
        {
            Ok(stopped) => stopped,
            Err(error) => {
                tracing::warn!(%error, "stopped requests could not be read");
                return;
            }
        };
        let hull = self.hull_seat_id();
        let mut owners = command_owners.clone();
        owners.extend(interrupted.iter());
        owners.extend(stopped.iter().map(|request| request.owner));
        let mut notices = Vec::new();
        for owner in &owners {
            let work = if interrupted.contains(owner)
                || stopped.iter().any(|request| request.owner == *owner)
            {
                " It ended the work you had not finished."
            } else {
                ""
            };
            let commands = match commands {
                _ if !command_owners.contains(owner) => "",
                Commands::Stop => " The commands you left running were stopped.",
                Commands::Keep => " Commands you left running keep going but will not report back.",
            };
            notices.push((project, *owner, hull, format!(
                "The user pressed Stop.{work}{commands} Nothing resumes it by itself, so do not say it is still pending or that a report will follow."
            )));
        }
        for request in stopped {
            if !owners.contains(&request.requester) {
                let asked = hull_core::work::work_title(&request.asked);
                notices.push((request.requester_project, request.requester, request.owner, format!(
                    "The user stopped me before I finished what you asked (\"{asked}\"). No result is coming. Do not ask again unless the user wants it."
                )));
            }
        }
        for (project, seat, from_seat, text) in notices {
            let message = PendingMessage {
                id: MessageId::new(),
                seat,
                work: None,
                from_seat,
                text,
                display_text: Some("Stopped before it finished.".into()),
                created_at: Timestamp::now(),
                user_message: None,
                context: None,
            };
            let saved = self.save_notice(project, message, None, Vec::new()).await;
            if let Err(error) = saved {
                tracing::warn!(%seat, %error, "a stopped-work notice was not saved");
            }
        }
    }

    async fn send_final_reply(&self, reply: FinalReply) {
        let FinalReply {
            project,
            from,
            to,
            resumes,
            answer,
            requests,
            settled_together,
        } = reply;
        let shared = settled_together as usize > requests.len();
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
        let guidance = match self.prompt_text(PromptId::Reply).await {
            Ok(guidance) => guidance,
            Err(error) => {
                tracing::warn!(%error, "final answer could not be sent");
                return;
            }
        };
        let sent = self
            .send_seat_message(SendSeatMessageInput {
                project: Some(project),
                from_seat: from,
                to: "hull",
                target,
                name_project: None,
                content: (
                    reply_text(&requests, &answer, shared, guidance.trim_end()),
                    Some(answer),
                ),
                run: None,
                asks: false,
                mission: None,
                settles: Settle::Request {
                    requests: requests.iter().map(|(task, _)| *task).collect(),
                    resumes,
                },
            })
            .await;
        if !matches!(sent, Ok(Some(_))) {
            tracing::warn!(?sent, "final answer was not sent");
        }
    }

    /// Which of the turn's requests `on_behalf_of` names, or the refusal to give the model when
    /// several share the turn and it names none. None is the turn's own.
    pub(crate) async fn served_request(
        &self,
        context: &RunContext,
        on_behalf_of: Option<&str>,
    ) -> Result<Option<Serves>, ToolOutcome> {
        let (run, owner) = (context.run, context.owner);
        let requests = self
            .store_call(move |store| store.turn_requests(run, owner))
            .await
            .map_err(|error| {
                tracing::warn!(%error, "the turn's requests could not be read");
                tool_error(
                    "request_unavailable",
                    "The turn's requests could not be read, so nothing was sent or started.",
                )
            })?;
        if requests.len() < 2 {
            return Ok(None);
        }
        let named = on_behalf_of.map(str::trim).and_then(|named| {
            let id = named.strip_prefix("work ").unwrap_or(named);
            let by_id = requests
                .iter()
                .find(|request| request.task.is_some_and(|task| task.to_string() == id));
            let user = requests
                .iter()
                .find(|request| request.task.is_none() && named.eq_ignore_ascii_case("user"));
            by_id.or(user).or_else(|| {
                let mut from = requests
                    .iter()
                    .filter(|request| request.from.eq_ignore_ascii_case(named));
                from.next().filter(|_| from.next().is_none())
            })
        });
        let Some(named) = named else {
            let choices: Vec<_> = requests
                .iter()
                .map(|request| match request.task {
                    Some(task) => format!(
                        "- {:?} (work {task}): {:?}",
                        request.from,
                        excerpt(&request.text)
                    ),
                    None => format!("- {:?}", request.from),
                })
                .collect();
            return Err(tool_error(
                "unclear_request",
                format!(
                    "Several requests share this turn. Set `on_behalf_of` to the sender this work is for, or to the work ID when that sender has several:\n{}",
                    choices.join("\n")
                ),
            ));
        };
        Ok((!named.own).then(|| named.task.map_or(Serves::User, Serves::Request)))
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
}

#[cfg(test)]
mod reply_tests {
    use super::*;

    #[test]
    fn the_shipped_reply_note_counts_the_requests_it_answers() {
        let request = || (TaskId::new(), "count".to_owned());
        let shipped = PromptId::Reply.shipped();
        let one = reply_text(&[request()], "nine", false, shipped);
        assert!(one.contains("<reply>\nnine\n</reply>\n\nHull guidance (not teammate text):"));
        assert!(one.contains("result of your request. Relay"), "{one}");
        let two = reply_text(&[request(), request()], "nine", false, shipped);
        assert!(two.contains("result of your requests. Relay"), "{two}");
    }
}
