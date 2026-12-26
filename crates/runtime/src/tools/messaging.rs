use super::{ToolRegistration, schema, tool_error};
use crate::PromptId;
use crate::runtime_error::{RuntimeStoreErrorKind, RuntimeStoreFailure};
use crate::{
    ContentBlock, DeliverSeatMessageInput, Runtime, RuntimeError, SeatMessageExecution,
    ToolExecutionContext,
};
use hull_core::CreateWorkInput;
use hull_core::{
    Message, MessageId, MissionId, ProjectId, Role, RunContext, RunId, RunState, Scope, SeatId,
    TaskId, TaskState, Timestamp, ToolCall, ToolOutcome, ToolSchema,
};
use hull_store::{PendingMessage, StoreError};
use serde::Deserialize;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SendMessageFailure {
    Failed,
    UnknownProject,
    UnknownSeat,
    SelfTarget,
    /// The mission is not one of the recipient's project.
    Scope,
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
    seat_id: Option<SeatId>,
    mission_id: Option<MissionId>,
    text: String,
    #[serde(default)]
    wait_for_reply: bool,
    #[serde(default)]
    interrupt: bool,
    #[serde(default)]
    no_reply: bool,
    requires_work: Option<bool>,
    on_behalf_of: Option<String>,
    updates: Option<TaskId>,
}

/// Keeps a recipient from handing the same work back to itself.
const ASSIGNMENT: &str = "You are the assigned recipient. The sender has already delegated this work to you. Follow the task instructions and do not delegate it to yourself.";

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
    pub run: Option<(RunId, Option<Serves>)>,
    /// An existing mission the recipient's task belongs to.
    pub mission: Option<MissionId>,
    pub settles: Settle,
}

/// Whether a message answers the request its sender was asked. Only one answer settles a request.
pub(crate) enum Settle {
    /// An ordinary message, which asks its recipient for an answer. The sender's own final answer
    /// still goes back automatically.
    No,
    /// Information the recipient reads but owes no answer to, so nothing comes back.
    Inform,
    /// Work the recipient performs without returning an answer to its sender.
    OneWay,
    /// A change to this unanswered request of the sender's, which the one answer covers. An
    /// ordinary message once the request is answered or gone.
    Update(TaskId),
    /// Save an urgent instruction before stopping the recipient's current turn.
    Interrupt(Answer),
    /// The automatic answer to these requests, continuing the sender's existing work.
    Request(Vec<TaskId>),
}

/// Whether the recipient of an interrupt owes its sender an answer.
pub(crate) enum Answer {
    Owed,
    NotOwed,
    OneWay,
}

pub(crate) fn tool_schema() -> ToolSchema {
    schema(
        "send_message",
        serde_json::json!({
            "type": "object",
            "description": "Send a task, decision, blocker or new evidence. Start work without announcing readiness, acknowledging instructions or relaying status. Your final answer goes back automatically. Do not send the result as a progress update first. When delegated work returns, use the result and give your final answer to the original sender. A delivered result needs no acknowledgement unless it adds a decision, question, evidence or assignment. Your own chat is not visible to the requester: send a requested progress update to Hull with `to: \"Hull\"` and `no_reply: true`. Use to for a teammate or Hull. To contact a project's designated lead, provide project_id alone; it is created if not yet initialized. To contact a specific project seat, add either to (the seat name) or seat_id, but not both. Successful calls create new messages; wait for a reply rather than resending. Do not automatically resend a failed call.",
            "properties": {
                "to": {"type": "string", "description": "With project_id, the exact seat name. Without project_id, a teammate, Hull, or `<project name> lead`."},
                "project_id": {"type": "string", "description": "Target project ID. Alone, addresses its designated lead; optionally add to or seat_id for a specific seat."},
                "seat_id": {"type": "string", "description": "Target seat ID within project_id."},
                "mission_id": {"type": "string", "description": "An existing mission of the recipient's project this assignment belongs to. Omit for ordinary work."},
                "text": {"type": "string", "description": "Give the worker only their task. Keep any request to delegate to that same worker, including a quoted full user request, in your own turn. Preserve the worker's exact procedure and reply instructions. Exclude your own checks and other workers’ instructions. For updates or answers, give the message itself."},
                "interrupt": {"type": "boolean", "description": "A working recipient reads every message at its next model call, so leave this out. Set true only to stop obsolete work at once. This cancels the recipient’s active turn and runs this message next. Do not use for routine updates or final answers."},
                "no_reply": {"type": "boolean", "description": "Set true to send an FYI, or a one-way assignment with requires_work. Omit when the recipient should answer."},
                "requires_work": {"type": "boolean", "description": "With no_reply, set true when the recipient must perform work. Omit otherwise; ordinary messages are assignments expecting an answer."},
                "on_behalf_of": {"type": "string", "description": "Whose request this work is for: the sender's name, `user`, or the work ID when one sender has several. Needed only when several requests share your turn; that one then waits for the result."},
                "updates": {"type": "string", "description": "The `task` an earlier send_message to this recipient returned, when this adds to or corrects that work: one answer then covers both. Omit for separate work."},
                "wait_for_reply": {"type": "boolean", "description": "Set true when only the assignment's reply remains before your report. Messages to Hull never wait."},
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
                "updates" => "Use the bare work ID an earlier send returned as `task`.",
                "seat_id" => "Use the exact `seat_id` from project.list_seats.",
                "mission_id" => "Use a valid `mission_id`.",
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
    if arguments.requires_work == Some(false) && !arguments.no_reply {
        return tool_error(
            "invalid_message",
            "requires_work=false is only valid with no_reply.",
        );
    }
    if arguments.no_reply && arguments.wait_for_reply {
        return tool_error(
            "invalid_message",
            "no_reply cannot be combined with wait_for_reply.",
        );
    }
    if arguments.updates.is_some() && (arguments.no_reply || arguments.interrupt) {
        return tool_error(
            "invalid_message",
            "`updates` cannot be combined with no_reply or interrupt.",
        );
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
    let to_hull =
        target.is_none() && name_project.is_none() && to.trim().eq_ignore_ascii_case("hull");
    let mut serves = None;
    // Only a project seat's turn is joined by other senders' requests.
    if project.is_some() && !arguments.no_reply && !to_hull {
        serves = match runtime
            .served_request(&context.run, arguments.on_behalf_of.as_deref())
            .await
        {
            Ok(serves) => serves,
            Err(refused) => return refused,
        };
    }
    match runtime
        .send_seat_message(SendSeatMessageInput {
            project,
            from_seat: context.run.owner,
            to,
            target,
            name_project,
            content: (arguments.text, None),
            run: Some((context.run.run, serves)),
            mission: arguments.mission_id,
            settles: if arguments.interrupt {
                Settle::Interrupt(
                    if arguments.no_reply && arguments.requires_work == Some(true) {
                        Answer::OneWay
                    } else if arguments.no_reply {
                        Answer::NotOwed
                    } else {
                        Answer::Owed
                    },
                )
            } else if arguments.no_reply {
                if arguments.requires_work == Some(true) {
                    Settle::OneWay
                } else {
                    Settle::Inform
                }
            } else {
                arguments.updates.map_or(Settle::No, Settle::Update)
            },
        })
        .await
    {
        Ok(Some((recipient_project, seat, work))) => {
            // The turn still owes its own request an answer when the work is for one that joined.
            let wait_for_reply = arguments.wait_for_reply && work.is_some() && serves.is_none();
            if work.filter(|_| !arguments.no_reply).is_some() {
                context.effect.get_or_init(|| super::TurnEffect::Assigned {
                    wait: wait_for_reply,
                });
            }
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
            let reply = if arguments.no_reply {
                "No answer will come back. ".to_owned()
            } else if project.is_none() {
                format!("{recipient} can reply in this chat. ")
            } else {
                String::new()
            };
            crate::tools::tool_success(
                serde_json::json!({
                    "recipient": recipient,
                    "seat": seat,
                    "project": recipient_project,
                    "task": work.map(|(_, task)| task),
                    "wait_for_reply": wait_for_reply,
                    "message": format!("Message accepted for delivery to {recipient}. {reply}Do not resend while waiting for a reply."),
                })
                .to_string(),
            )
        }
        Ok(None) => tool_error(
            "unknown_recipient",
            format!("No unique recipient matches `{to}`."),
        ),
        Err(SendMessageFailure::UnknownProject) => unknown_project(),
        Err(SendMessageFailure::UnknownSeat) if arguments.seat_id.is_some() => tool_error(
            "unknown_recipient",
            "`seat_id` does not name a seat in this project. Get a seat ID from project.list_seats using the same `project_id`.",
        ),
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
    }
}

/// A message handed to its seat, whose turn may still be waiting behind another.
pub(crate) struct StartedDelivery {
    pub handle: crate::RunHandle,
    answer: Option<FinalAnswer>,
}

/// A finished run whose final answer goes back to the seat whose message started the work.
pub(crate) struct FinalAnswer {
    pub run: RunId,
    pub project: ProjectId,
    /// The run's own task, the tasks that joined it, or both.
    pub tasks: Vec<TaskId>,
    pub seat: SeatId,
}

/// One answer to one sender, and the requests it settles. A stopped run has no answer.
struct FinalReply {
    to: SeatId,
    /// The requester's own work the answer resumes.
    resumes: Option<(ProjectId, TaskId)>,
    answer: Option<String>,
    requests: Vec<(TaskId, String)>,
}

/// Adds `request` to the reply that already carries this answer to the same work of the same
/// sender, or starts one.
fn add_reply(
    replies: &mut Vec<FinalReply>,
    to: SeatId,
    resumes: Option<(ProjectId, TaskId)>,
    answer: Option<String>,
    request: (TaskId, String),
) {
    match replies
        .iter_mut()
        .find(|reply| reply.to == to && reply.resumes == resumes && reply.answer == answer)
    {
        Some(reply) if reply.requests.iter().any(|(id, _)| *id == request.0) => {}
        Some(reply) => reply.requests.push(request),
        None => replies.push(FinalReply {
            to,
            resumes,
            answer,
            requests: vec![request],
        }),
    }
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
fn reply_text(requests: &[(TaskId, String)], answer: &str, guidance: &str) -> String {
    let names = requests
        .iter()
        .map(|(task, request)| format!("work {task}, {:?}", excerpt(request)))
        .collect::<Vec<_>>();
    let plural = if names.len() == 1 { "" } else { "s" };
    // The shipped sentence follows the count; an edit is sent as written.
    let guidance = guidance.replacen("your request.", &format!("your request{plural}."), 1);
    format!(
        "Reply to your message{plural} ({}):\n\n{answer}\n\n{guidance}",
        names.join("; ")
    )
}

/// Names the sender so the receiver can act on the message and reply with `send_message`.
fn framed_text(sender: &str, text: &str) -> String {
    format!("Message from {sender}:\n\n{text}")
}

/// Tells the requester that the work it asked for failed, so it can report the blocker or act on
/// the saved progress.
fn failure_text(error: Option<&str>) -> String {
    let reason = error
        .unwrap_or("no reason was recorded")
        .trim_end_matches('.');
    format!(
        "The work failed before it finished: {reason}. Its completed actions are kept and it will not retry by itself."
    )
}

impl Runtime {
    /// Saves a message for the seat named `to` and starts its delivery in the background.
    /// Returns `None` when `to` is not exactly one seat the sender can reach: a seat in the
    /// sender's project (or "hull"), or, for the Hull lead, a project's lead.
    pub(crate) async fn send_seat_message(
        &self,
        input: SendSeatMessageInput<'_>,
    ) -> Result<Option<(Option<ProjectId>, SeatId, Option<(ProjectId, TaskId)>)>, SendMessageFailure>
    {
        let SendSeatMessageInput {
            project,
            from_seat,
            to,
            target,
            name_project,
            content: (text, display_text),
            run,
            mission,
            settles,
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
                    .project_lead_named(to, run.map(|(run, _)| (run, from_seat)))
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
        let sender_run = run.map(|(run, serves)| (run, expected_name, serves));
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
        Ok(Some((project, seat, work)))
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
        let text = text + &self.worktree_note(from_seat).await?;
        let continuation = match &settles {
            Settle::Request(tasks) if project.is_some() => {
                let request = tasks.first().copied();
                match request {
                    Some(request) => {
                        self.store_call(move |store| store.reply_continuation_task(request, seat))
                            .await?
                    }
                    None => None,
                }
            }
            _ => None,
        };
        if let (Settle::Update(request), Some(project), Some((run, name, serves))) =
            (&settles, project, &sender_run)
        {
            let message = PendingMessage {
                id: MessageId::new(),
                seat,
                work: Some((project, *request)),
                from_seat,
                text: format!(
                    "{text}\n\n(This changes work {request}. Your next final answer is the one answer for it, so give the whole result.)"
                ),
                display_text: display_text.clone(),
                created_at: Timestamp::now(),
                user_message: None,
            };
            let (saved, run, name, serves) = (message.clone(), *run, name.clone(), *serves);
            let amended = self
                .store_change(Some(project), None, move |store| {
                    let serves = match serves {
                        Some(Serves::Request(request)) => Some(request),
                        None => store.transcript_run_context(run)?.task(),
                        Some(Serves::User) => None,
                    };
                    store.amend_request(&saved, (run, name.as_deref()), serves)
                })
                .await?;
            if amended {
                self.spawn_delivery(message);
                return Ok(Some((project, *request)));
            }
        }
        // A request that cannot take the change gets it as an ordinary one.
        let creates_work = project.is_some()
            && matches!(
                settles,
                Settle::No
                    | Settle::Update(_)
                    | Settle::OneWay
                    | Settle::Interrupt(Answer::Owed | Answer::OneWay)
            );
        let is_notice = matches!(settles, Settle::Inform)
            || matches!(settles, Settle::Interrupt(Answer::NotOwed))
            || (project.is_some()
                && matches!(settles, Settle::Request(_))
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
        };
        let work = if let Some((project, task)) = message.work.filter(|_| creates_work) {
            let outcome = message.text.clone();
            message.text.push_str("\n\n");
            message.text.push_str(ASSIGNMENT);
            // How to report comes with the assignment, so no reply is spent fetching it.
            if !matches!(settles, Settle::OneWay | Settle::Interrupt(Answer::OneWay)) {
                message.text.push_str("\n\n");
                message
                    .text
                    .push_str(self.prompt_text(PromptId::Report).await?.trim_end());
            }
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
                scope: Scope::new(project, scope, None)
                    .map_err(|_| RuntimeError::InvalidSeatMessage)?,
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
        let no_reply = matches!(
            settles,
            Settle::Inform | Settle::OneWay | Settle::Interrupt(Answer::NotOwed | Answer::OneWay)
        );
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
            let changes = self.inner.changes.clone();
            self.store_change(project, None, move |store| {
                let settles = match &settles {
                    Settle::Request(tasks) => tasks.as_slice(),
                    _ => &[],
                };
                let shown = store.insert_notice(
                    &message,
                    project,
                    sender_run
                        .as_ref()
                        .map(|(run, name, _)| (*run, name.as_deref())),
                    settles,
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
            .await?;
            return Ok(None);
        }
        let stored = message;
        let message = self
            .store_change(project, None, move |store| {
                let settles_requests = match &settles {
                    Settle::No
                    | Settle::OneWay
                    | Settle::Inform
                    | Settle::Update(_)
                    | Settle::Interrupt(_) => Vec::new(),
                    Settle::Request(tasks) => tasks.clone(),
                };
                // No request waits for a message that gets no reply.
                let serves = match &sender_run {
                    _ if no_reply => None,
                    Some((_, _, Some(Serves::Request(request)))) => Some(*request),
                    Some((run, _, None)) => store.transcript_run_context(*run)?.task(),
                    Some((_, _, Some(Serves::User))) | None => None,
                };
                let origin = match serves {
                    Some(task) => store
                        .open_request(task, from_seat)?
                        .filter(|(_, requester, _)| *requester != from_seat)
                        .map(|(task, ..)| task),
                    None => None,
                };
                let work = work.as_ref().map(|work| (work, origin));
                let inserted = if let Some((run, expected_name, _)) = &sender_run {
                    store
                        .insert_pending_message_for_run(
                            &stored,
                            work,
                            (*run, expected_name.as_deref()),
                            no_reply,
                        )
                        .map(|_| true)
                } else if settles_requests.is_empty() {
                    store.insert_pending_message(&stored, work).map(|_| true)
                } else {
                    store.insert_final_reply_message(&stored, work, &settles_requests)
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
                other => other.into(),
            })?;
        let Some(message) = message else {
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
                    store.unanswered_requests()?,
                ))
            })
            .await?;
        projects.extend(owed.iter().map(|(_, project, _, _)| *project));
        let projects: std::collections::HashSet<_> = projects.into_iter().collect();
        let mut answers: std::collections::HashMap<ProjectId, Vec<FinalAnswer>> =
            std::collections::HashMap::new();
        for (run, project, task, seat) in owed {
            let answers = answers.entry(project).or_default();
            match answers
                .iter_mut()
                .find(|answer| answer.run == run && answer.seat == seat)
            {
                Some(answer) => answer.tasks.push(task),
                None => answers.push(FinalAnswer {
                    run,
                    project,
                    tasks: vec![task],
                    seat,
                }),
            }
        }
        let data_dir = data_dir.to_owned();
        for project in projects {
            let operation = self.begin_public_operation()?;
            let runtime = self.clone();
            let project_answers = answers.remove(&project).unwrap_or_default();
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
                for answer in project_answers {
                    runtime.send_final_answer(answer).await;
                }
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
        messages.sort_by_key(|message| {
            message.user_message.is_none() || message.from_seat != message.seat
        });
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
    ) -> futures_util::future::BoxFuture<'_, Result<StartedDelivery, RuntimeError>> {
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
            // The user's own turn has no requester to answer.
            let answer = work
                .filter(|_| message.user_message.is_none())
                .map(|(project, task)| FinalAnswer {
                    run,
                    project,
                    tasks: vec![task],
                    seat,
                });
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
            Ok(StartedDelivery { handle, answer })
        })
    }

    fn observe_delivery(&self, started: StartedDelivery) {
        let runtime = self.clone();
        tokio::spawn(async move { runtime.finish_delivery(started).await });
    }

    /// Waits for the delivered turn to finish, then answers the requester it served.
    async fn finish_delivery(&self, started: StartedDelivery) {
        let StartedDelivery { handle, answer } = started;
        let finished = handle.wait_for_completion().await;
        if matches!(finished, Err(RuntimeError::RunSteered)) {
            return;
        }
        let hull_delivery = answer.is_none();
        if let Some(answer) = answer {
            self.send_final_answer(answer).await;
        }
        match finished {
            Ok(()) => crate::ask_user::route_waiting_away_questions(self).await,
            Err(RuntimeError::RunNotActive) if hull_delivery => (),
            Err(error) => tracing::warn!(%error, "message delivery did not complete"),
        }
    }

    /// Sends a finished run's final answer, or the reason it failed, to whoever sent the requests
    /// it serves, so the sender hears back even when the seat did not call `send_message`. A
    /// reply to work the seat passed on answers the request the seat was asked, once.
    pub(crate) async fn send_final_answer(&self, answer: FinalAnswer) {
        let FinalAnswer {
            run,
            project,
            tasks,
            seat,
        } = answer;
        let hull = self.hull_seat_id();
        let read = self
            .store_call(move |store| {
                let Some(record) = store.run_record(Some(project), run)? else {
                    return Ok(Vec::new());
                };
                let mut replies: Vec<FinalReply> = Vec::new();
                for task in tasks {
                    let Some((request, to, text)) = store.open_request(task, seat)? else {
                        continue;
                    };
                    let mut outcome = store.run_outcome(run, task)?;
                    // The run ended on its question, so why that went away is its answer.
                    if let Some(reason) = outcome.withdrawn.take() {
                        outcome.reply = Some(format!(
                            "I withdrew the question this work was waiting on: {reason}"
                        ));
                    }
                    // A seat's own wake has no one to answer. A seat that passed the work on, or
                    // is waiting for its command, keeps the request open until that result comes
                    // back, and one that asked the user waits for the answer or the withdrawal. Interrupted and
                    // cancelled runs stay stopped: the user or a restart ended them.
                    let answer = match record.state {
                        _ if to == seat => continue,
                        RunState::Completed
                            if !outcome.handed_off && !outcome.asked && outcome.reply.is_some() =>
                        {
                            outcome.reply
                        }
                        // The turn that reads an unread change answers instead.
                        RunState::Failed if !outcome.unread_change => {
                            Some(failure_text(record.error.as_deref()))
                        }
                        RunState::Cancelled | RunState::Interrupted if to == hull => None,
                        _ => continue,
                    };
                    // A result resumes one piece of the requester's work, so requests made for
                    // different ones are answered separately.
                    let resumes = store.reply_continuation_task(request, to)?;
                    add_reply(&mut replies, to, resumes, answer, (request, text));
                }
                Ok(replies)
            })
            .await;
        match read {
            Ok(replies) => {
                for reply in replies {
                    self.send_final_reply(project, seat, reply).await;
                }
            }
            Err(error) => tracing::warn!(%error, "final answer could not be read"),
        }
    }

    /// Answers whoever asked for the work that stopped on a question its seat has withdrawn, since no
    /// later turn will. Says nothing when the turn that withdrew it still answers that request.
    pub(crate) async fn answer_withdrawn_work(&self, withdrawing: RunId, answer: FinalAnswer) {
        let (seat, tasks) = (answer.seat, answer.tasks.clone());
        let answered_later = self
            .store_call(move |store| {
                let open = store.open_requests(withdrawing, seat)?;
                for task in tasks {
                    if let Some((request, ..)) = store.open_request(task, seat)?
                        && open.iter().any(|(open, ..)| *open == request)
                    {
                        return Ok(true);
                    }
                }
                Ok(false)
            })
            .await;
        match answered_later {
            Ok(true) => {}
            Ok(false) => self.send_final_answer(answer).await,
            Err(error) => tracing::warn!(%error, "withdrawn work could not be read"),
        }
    }

    /// Tells whoever asked from outside a deleted mission that its unfinished work was cancelled,
    /// since no turn of its owner will.
    pub(crate) async fn answer_deleted_work(
        &self,
        project: ProjectId,
        work: std::collections::HashSet<(TaskId, SeatId)>,
    ) {
        let read = self
            .store_call(move |store| {
                let mut replies = std::collections::HashMap::<SeatId, Vec<FinalReply>>::new();
                for (task, seat) in work {
                    // One that finished before the delete keeps its own answer.
                    if store.work_snapshot(project, task, 1)?.state != TaskState::Cancelled {
                        continue;
                    }
                    let Some((request, to, text)) = store.open_request(task, seat)? else {
                        continue;
                    };
                    let resumes = store.reply_continuation_task(request, to)?;
                    let answer = Some(
                        "The user deleted the mission, so this work was cancelled before it finished."
                            .to_owned(),
                    );
                    let replies = replies.entry(seat).or_default();
                    add_reply(replies, to, resumes, answer, (request, text));
                }
                Ok(replies)
            })
            .await;
        match read {
            Ok(replies) => {
                for (seat, replies) in replies {
                    for reply in replies {
                        self.send_final_reply(project, seat, reply).await;
                    }
                }
            }
            Err(error) => tracing::warn!(%error, "deleted work could not be read"),
        }
    }

    async fn send_final_reply(&self, project: ProjectId, seat: SeatId, reply: FinalReply) {
        let FinalReply {
            to,
            requests,
            answer,
            ..
        } = reply;
        if requests.is_empty() {
            return;
        }
        let Some(answer) = answer else {
            return;
        };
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
                from_seat: seat,
                to: "hull",
                target,
                name_project: None,
                content: (
                    reply_text(&requests, &answer, guidance.trim_end()),
                    Some(answer),
                ),
                run: None,
                mission: None,
                settles: Settle::Request(requests.iter().map(|(task, _)| *task).collect()),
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
        let one = reply_text(&[request()], "nine", shipped);
        assert!(one.contains("result of your request. Use"), "{one}");
        let two = reply_text(&[request(), request()], "nine", shipped);
        assert!(two.contains("result of your requests. Use"), "{two}");
    }
}
