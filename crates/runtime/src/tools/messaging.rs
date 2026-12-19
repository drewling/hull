use super::{ToolRegistration, schema, tool_error};
use crate::runtime_error::{RuntimeStoreErrorKind, RuntimeStoreFailure};
use crate::{
    ContentBlock, DeliverSeatMessageInput, Runtime, RuntimeError, SeatMessageExecution,
    ToolExecutionContext,
};
use hull_core::CreateWorkInput;
use hull_core::{
    Message, MessageId, MissionId, ProjectId, Role, RunId, RunState, Scope, SeatId, SliceId,
    TaskId, Timestamp, ToolCall, ToolOutcome, ToolSchema,
};
use hull_store::{PendingMessage, StoreError};
use serde::Deserialize;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SendMessageFailure {
    Failed,
    UnknownProject,
    UnknownSeat,
    SelfTarget,
    /// The mission or slice is not one of the recipient's project, or the slice is not in the mission.
    Scope,
    /// The revised task is not an assignment the sender made to a project seat.
    Revision,
}

impl From<RuntimeError> for SendMessageFailure {
    fn from(error: RuntimeError) -> Self {
        match error {
            RuntimeError::Store(failure)
                if failure.direct_kind() == RuntimeStoreErrorKind::ProjectNotFound =>
            {
                Self::UnknownProject
            }
            RuntimeError::Store(failure)
                if failure.0.is_kind(&StoreError::Work(
                    hull_store::WorkErrorKind::RevisionNotFound,
                )) =>
            {
                Self::Revision
            }
            RuntimeError::Store(failure)
                if failure
                    .0
                    .is_kind(&StoreError::Work(hull_store::WorkErrorKind::RevisionScope)) =>
            {
                Self::Scope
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
    slice_id: Option<SliceId>,
    revises_task_id: Option<TaskId>,
    text: String,
    #[serde(default)]
    wait_for_reply: bool,
    #[serde(default)]
    interrupt: bool,
    #[serde(default)]
    no_reply: bool,
    requires_work: Option<bool>,
}

pub(crate) struct SendSeatMessageInput<'a> {
    pub project: Option<ProjectId>,
    pub from_seat: SeatId,
    pub to: &'a str,
    pub target: Option<(ProjectId, SeatId)>,
    pub name_project: Option<ProjectId>,
    pub content: (String, Option<String>),
    pub run: Option<RunId>,
    /// An existing mission, or slice of it, the recipient's task belongs to.
    pub mission: Option<MissionId>,
    pub slice: Option<SliceId>,
    pub settles: Settle,
}

/// Whether a message answers the request its sender was asked. Only one answer settles a request.
pub(crate) enum Settle {
    /// A question or other message that needs immediate delivery. The sender's final answer still
    /// goes back automatically.
    No,
    /// A follow-up to an earlier assignment the sender made; it joins that assignment's next call.
    Revision(TaskId),
    /// Information the recipient reads but owes no answer to, so nothing comes back.
    Inform,
    /// Work the recipient performs without returning an answer to its sender.
    OneWay,
    /// Save an urgent instruction before stopping the recipient's current turn.
    Interrupt(Answer),
    /// The seat's own message, read by the turn that answers this open request of its own. Its task
    /// takes the request's title.
    Continue { request: TaskId, title: String },
    /// The automatic answer to these requests, whose task takes the first one's title.
    Request { tasks: Vec<TaskId>, title: String },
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
            "description": "Send a task, decision, blocker or new evidence. Start work without announcing readiness, acknowledging instructions or relaying status. Your final answer goes back automatically. Do not send the result as a progress update first. When delegated work returns, use the result and give your final answer to the original sender. A delivered result needs no acknowledgement unless it adds a decision, question, evidence or assignment. Use to for a teammate or Hull. To contact a project's designated lead, provide project_id alone; it is created if not yet initialized. To contact a specific project seat, add either to (the seat name) or seat_id, but not both. Successful calls create new messages; wait for a reply rather than resending. Do not automatically resend a failed call.",
            "properties": {
                "to": {"type": "string", "description": "With project_id, the exact seat name. Without project_id, a teammate, Hull, or `<project name> lead`."},
                "project_id": {"type": "string", "description": "Target project ID. Alone, addresses its designated lead; optionally add to or seat_id for a specific seat."},
                "seat_id": {"type": "string", "description": "Target seat ID within project_id."},
                "mission_id": {"type": "string", "description": "An existing mission of the recipient's project this assignment belongs to. Omit for ordinary work."},
                "slice_id": {"type": "string", "description": "An existing slice of that mission; its mission is implied. Omit for ordinary work."},
                "revises_task_id": {"type": "string", "description": "For a follow-up to an assignment already in progress, pass that task ID. It joins the assignment's next model call; its mission and slice are inherited and any explicit scope must match."},
                "text": {"type": "string", "description": "Give the worker their task directly. Omit the instruction to contact that worker. Preserve their exact procedure and reply instructions. Exclude your own checks and other workers’ instructions. For updates or answers, give the message itself."},
                "interrupt": {"type": "boolean", "description": "Project seats normally read notices, replies and linked revisions at the next model call; new assignments wait their turn. Set true only for a time-critical change that cannot wait, such as an instruction to stop obsolete work. This cancels the recipient’s active turn and runs this message next. Do not use for routine updates or final answers."},
                "no_reply": {"type": "boolean", "description": "Set true with requires_work to send a one-way assignment or an FYI. Omit when the recipient should answer."},
                "requires_work": {"type": "boolean", "description": "Required with no_reply: true when the recipient must perform work; false for an FYI or progress update. Omit otherwise; ordinary messages are assignments expecting an answer."},
                "wait_for_reply": {"type": "boolean", "description": "For project work, set true on the last assignment only when waiting is all that remains. When replying to Hull, set true for a question needing an immediate answer. Omit for updates, which are delivered separately."},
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
                "seat_id" => "Use the exact `seat_id` from project.list_seats.",
                "mission_id" => "Use a valid `mission_id`.",
                "slice_id" => "Use a valid `slice_id`.",
                _ => "Supply `text` as a string and check the send_message arguments.",
            };
            return tool_error("invalid_message", hint);
        }
    };
    if arguments.revises_task_id.is_some() && (arguments.no_reply || arguments.interrupt) {
        return tool_error(
            "invalid_message",
            "revises_task_id is only for a new assignment expecting a result.",
        );
    }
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
    if arguments.no_reply && arguments.requires_work.is_none() {
        return tool_error(
            "invalid_message",
            "Set requires_work to true for a one-way assignment or false for information when no_reply is true.",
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
    match runtime
        .send_seat_message(SendSeatMessageInput {
            project,
            from_seat: context.run.owner,
            to,
            target,
            name_project,
            content: (arguments.text, None),
            run: Some(context.run.run),
            mission: arguments.mission_id,
            slice: arguments.slice_id,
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
            } else if let Some(task) = arguments.revises_task_id {
                Settle::Revision(task)
            } else {
                Settle::No
            },
        })
        .await
    {
        Ok(Some((seat, work))) => {
            // Waiting ends the turn without an answer, so a turn that other requests joined goes on
            // until it has answered them.
            let (run, owner) = (context.run.run, context.run.owner);
            let answers_first = arguments.wait_for_reply
                && runtime
                    .store_call(move |store| store.open_requests(run, owner))
                    .await
                    .inspect_err(|error| tracing::warn!(%error, "owed answers could not be read"))
                    .map_or(true, |owed| {
                        owed.iter().any(|(task, ..)| *task != owed[0].0)
                    });
            let wait_for_reply = arguments.wait_for_reply && work.is_some() && !answers_first;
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
            } else if answers_first {
                "Other requests joined this turn. Answer those now in your final answer; this one is answered when the reply returns. ".to_owned()
            } else {
                String::new()
            };
            let reported_work = (!arguments.no_reply).then_some(work).flatten();
            crate::tools::tool_success(
                serde_json::json!({
                    "recipient": recipient,
                    "seat": seat,
                    "project": reported_work.map(|(project, _)| project),
                    "task": reported_work.map(|(_, task)| task),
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
        Err(SendMessageFailure::Revision) => tool_error(
            "invalid_message",
            "`revises_task_id` must name an earlier assignment this seat sent within the recipient's project.",
        ),
        Err(SendMessageFailure::Scope) => tool_error(
            "invalid_scope",
            "`mission_id` and `slice_id` must name an existing mission or slice of the recipient's project, and the slice must belong to the mission; revision scope must match the original.",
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
    origin: Option<TaskId>,
    answer: Option<String>,
    requests: Vec<(TaskId, String)>,
}

/// Names the requests an automatic reply answers, so a sender with several outstanding
/// delegations can tell which one came back.
fn reply_text(requests: &[(TaskId, String)], answer: &str) -> String {
    let names = requests
        .iter()
        .map(|(task, request)| {
            let request = request.trim();
            let mut excerpt: String = request.chars().take(80).collect();
            if excerpt.len() < request.len() {
                excerpt.push_str("...");
            }
            format!("work {task}, {excerpt:?}")
        })
        .collect::<Vec<_>>();
    let plural = if names.len() == 1 { "" } else { "s" };
    format!(
        "Reply to your message{plural} ({}):\n\n{answer}\n\nThis is the completed result of your request{plural}. Do not acknowledge it with another message; use it to continue the requested work or report it to the user.",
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
    ) -> Result<Option<(SeatId, Option<(ProjectId, TaskId)>)>, SendMessageFailure> {
        let SendSeatMessageInput {
            project,
            from_seat,
            to,
            target,
            name_project,
            content: (text, display_text),
            run,
            mission,
            slice,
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
                    .project_lead_named(to, run.map(|run| (run, from_seat)))
                    .await?
                    .map(|(project, seat)| (Some(project), seat)),
            }
        };
        let Some((project, seat)) = recipient else {
            return Ok(None);
        };
        if matches!(settles, Settle::Revision(_)) && (project.is_none() || run.is_none()) {
            return Err(SendMessageFailure::Revision);
        }
        if seat == from_seat {
            return Err(SendMessageFailure::SelfTarget);
        }
        if expected_name.is_some() && run.is_none() {
            return Err(SendMessageFailure::Failed);
        }
        let scope = if mission.is_some() || slice.is_some() {
            let project = project.ok_or(SendMessageFailure::Scope)?;
            let resolved = self
                .store_call(move |store| store.delegation_scope(project, mission, slice))
                .await?;
            Some(resolved.ok_or(SendMessageFailure::Scope)?)
        } else {
            None
        };
        let sender_run = run.map(|run| (run, expected_name));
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
        Ok(Some((seat, work)))
    }

    /// Saves a message for a seat, in a project or Hull chat, and starts its delivery. A
    /// `sender_run` makes the save fail unless that run still owns the sender's project.
    ///
    /// The message's task serves the sender's oldest open request, so a delegated request stays
    /// open until its result comes back. An answer's task continues the request its reader had
    /// made it for.
    pub(crate) async fn queue_seat_message(
        &self,
        (project, seat): (Option<ProjectId>, SeatId),
        from_seat: SeatId,
        (text, display_text): (String, Option<String>),
        sender_run: Option<(RunId, Option<String>)>,
        scope: Option<(MissionId, Option<SliceId>)>,
        settles: Settle,
    ) -> Result<Option<(ProjectId, TaskId)>, SendMessageFailure> {
        // Opening a project drains its saved messages. Do that before saving this one.
        if let Some(project) = project {
            self.prepare_seat_project(project).await?;
        }
        let text = text + &self.worktree_note(from_seat).await?;
        let continuation = match &settles {
            Settle::Request { tasks, .. } if project.is_some() => {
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
        let creates_work = project.is_some()
            && matches!(
                settles,
                Settle::No
                    | Settle::OneWay
                    | Settle::Revision(_)
                    | Settle::Continue { .. }
                    | Settle::Interrupt(Answer::Owed | Answer::OneWay)
            );
        let is_notice = matches!(settles, Settle::Inform)
            || matches!(settles, Settle::Interrupt(Answer::NotOwed))
            || (project.is_some()
                && matches!(settles, Settle::Request { .. })
                && continuation.is_none());
        let message = PendingMessage {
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
        if is_notice && !matches!(settles, Settle::Interrupt(_)) {
            let changes = self.inner.changes.clone();
            self.store_change(project, None, move |store| {
                let settles = match &settles {
                    Settle::Request { tasks, .. } => tasks.as_slice(),
                    _ => &[],
                };
                let visible = store.insert_notice(
                    &message,
                    project,
                    sender_run
                        .as_ref()
                        .map(|(run, name)| (*run, name.as_deref())),
                    settles,
                )?;
                if let Some(run) = visible {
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
        let work = if creates_work {
            let (project, _) = message.work.expect("new work has a task");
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
            let title = match &settles {
                Settle::Request { title, .. } | Settle::Continue { title, .. } => title.clone(),
                _ => hull_core::work::work_title(&message.text),
            };
            message_work(&message, framed, scope, title)?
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
            let changes = self.inner.changes.clone();
            let queued = self
                .store_change(Some(project), None, move |store| {
                    let visible = store.insert_interrupt_notice(
                        &message,
                        project,
                        sender_run
                            .as_ref()
                            .map(|(run, name)| (*run, name.as_deref())),
                        active_run,
                    )?;
                    if let Some(run) = visible {
                        drop(changes.send(crate::RuntimeChange::Run(crate::RunChange {
                            project: Some(project),
                            owner: message.seat,
                            run,
                            state: None,
                        })));
                    }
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
                && let Some(urgent) = queue.messages.remove(index)
            {
                queue.messages.push_front(urgent);
                active.cancellation.cancel();
            }
            return Ok(None);
        }
        if is_notice {
            let changes = self.inner.changes.clone();
            self.store_change(project, None, move |store| {
                let visible = store.insert_notice(
                    &message,
                    project,
                    sender_run
                        .as_ref()
                        .map(|(run, name)| (*run, name.as_deref())),
                    &[],
                )?;
                if let Some(run) = visible {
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
            if let (Some((_, active)), Some(gate)) = (&recipient, boundary)
                && *gate
            {
                active.cancellation.cancel();
            }
            return Ok(None);
        }
        let stored = message;
        let message = self
            .store_change(project, None, move |store| {
                let owed = match &sender_run {
                    Some((run, _)) => store.open_requests(*run, from_seat)?,
                    None => Vec::new(),
                };
                let settles_requests = match &settles {
                    Settle::No
                    | Settle::OneWay
                    | Settle::Revision(_)
                    | Settle::Inform
                    | Settle::Interrupt(_)
                    | Settle::Continue { .. } => Vec::new(),
                    Settle::Request { tasks, .. } => tasks.clone(),
                };
                // A final answer continues the request its recipient was asked, as the
                // automatic one does.
                // A routine can deliver to Hull directly without a requesting seat.
                let origin = match (settles_requests.first(), &settles) {
                    (Some(request), _) => store.request_origin(*request)?,
                    (None, Settle::Continue { request, .. }) => Some(*request),
                    // The sender's own answer does not wait for it.
                    (None, _) if no_reply => None,
                    (None, _) => owed.first().map(|(task, _, _)| *task),
                };
                let work = work.as_ref().map(|work| (work, origin));
                let inserted = if let Some((run, expected_name)) = &sender_run {
                    store
                        .insert_pending_message_for_run(
                            &stored,
                            work,
                            (*run, expected_name.as_deref()),
                            no_reply,
                            match &settles {
                                Settle::Revision(task) => Some(*task),
                                _ => None,
                            },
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
                && let Some(urgent) = queue.messages.remove(index)
            {
                // Preserve every waiting message and their relative order.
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
        for project in projects {
            if let Err(error) = self.register_host_project_context(data_dir, project).await {
                tracing::warn!(%project, %error, "project with pending messages could not be opened");
            }
        }
        let runtime = self.clone();
        tokio::spawn(async move {
            runtime.deliver_saved_messages(None).await;
            // A run that finished before its answer was saved gets the answer it would have had.
            let mut answers: Vec<FinalAnswer> = Vec::new();
            for (run, project, task, seat) in owed {
                match answers.iter_mut().find(|answer| answer.run == run) {
                    Some(answer) => answer.tasks.push(task),
                    None => answers.push(FinalAnswer {
                        run,
                        project,
                        tasks: vec![task],
                        seat,
                    }),
                }
            }
            for answer in answers {
                runtime.send_final_answer(answer).await;
            }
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
            let execution = match execution_work {
                Some((scope, task)) => SeatMessageExecution {
                    run,
                    work: Some((scope, task)),
                    route: crate::RouteId::from("seat-model-selection"),
                    max_output_tokens: None,
                },
                None => self.hull_lead_execution(run)?,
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
                .send_to_seat(
                    DeliverSeatMessageInput {
                        seat,
                        message: initial_message,
                        execution,
                    },
                    Some(message),
                    None,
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
        // A command this turn started will wake the seat with its result, which the answer waits for.
        let waiting = self.inner.shell_tasks.waiting_for(run);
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
                    let mut outcome = store.run_outcome(run, task, request)?;
                    // The run ended on its question, so why that went away is its answer.
                    if let Some(reason) = outcome.withdrawn.take() {
                        outcome.reply = Some(format!(
                            "I withdrew the question this work was waiting on: {reason}"
                        ));
                    }
                    outcome.handed_off |= waiting && record.context.task() == Some(task);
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
                        RunState::Failed => Some(failure_text(record.error.as_deref())),
                        RunState::Cancelled | RunState::Interrupted if to == hull => None,
                        _ => continue,
                    };
                    // A result continues the one request it was made for, so requests made for
                    // different ones are answered separately.
                    let origin = store.request_origin(request)?;
                    match replies.iter_mut().find(|reply| {
                        reply.to == to && reply.origin == origin && reply.answer == answer
                    }) {
                        Some(reply) if reply.requests.iter().any(|(id, _)| *id == request) => {}
                        Some(reply) => reply.requests.push((request, text)),
                        None => replies.push(FinalReply {
                            to,
                            origin,
                            answer,
                            requests: vec![(request, text)],
                        }),
                    }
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

    async fn send_final_reply(&self, project: ProjectId, seat: SeatId, reply: FinalReply) {
        let FinalReply {
            to,
            requests,
            answer,
            ..
        } = reply;
        let Some((_, request)) = requests.first() else {
            return;
        };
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
        let sent = self
            .send_seat_message(SendSeatMessageInput {
                project: Some(project),
                from_seat: seat,
                to: "hull",
                target,
                name_project: None,
                content: (reply_text(&requests, &answer), Some(answer)),
                run: None,
                mission: None,
                slice: None,
                settles: Settle::Request {
                    tasks: requests.iter().map(|(task, _)| *task).collect(),
                    title: hull_core::work::work_title(request),
                },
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
}

/// The task that receives a message, created together with the saved message and starting from
/// its framed text. The Hull lead has no tasks.
fn message_work(
    message: &PendingMessage,
    framed: Message,
    scope: Option<(MissionId, Option<SliceId>)>,
    title: String,
) -> Result<Option<CreateWorkInput>, RuntimeError> {
    let Some((project, task)) = message.work else {
        return Ok(None);
    };
    Ok(Some(CreateWorkInput {
        task,
        scope: Scope::new(
            project,
            scope.map(|(mission, _)| mission),
            scope.and_then(|(_, slice)| slice),
        )
        .map_err(|_| RuntimeError::InvalidSeatMessage)?,
        title,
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
