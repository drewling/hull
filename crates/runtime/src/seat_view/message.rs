use super::RunHandle;
use crate::project_shell::Commands;
use crate::{RunAdmitted, Runtime, RuntimeError};
use hull_core::{ContentBlock, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::oneshot;

/// Execution settings used by a user-initiated seat message. The model, effort and speed come
/// from the seat when the run is admitted.
#[derive(Clone, Debug, PartialEq)]
pub struct SeatMessageExecution {
    pub run: RunId,
    /// None for the Hull lead, which runs with no project and no task.
    pub work: Option<(Scope, TaskId)>,
    pub max_output_tokens: Option<u32>,
}

/// User request to submit a message to a seat. Actor and source command are assigned by Runtime.
#[derive(Clone, Debug, PartialEq)]
pub struct DeliverSeatMessageInput {
    pub seat: SeatId,
    pub message: Message,
    pub execution: SeatMessageExecution,
    /// A busy seat reads it at its running turn's next model call instead of in a turn of its own.
    pub steer_busy: bool,
}

impl DeliverSeatMessageInput {
    pub(crate) fn project(&self) -> Option<ProjectId> {
        self.execution.work.map(|(scope, _)| scope.project())
    }
}

/// A message waiting for its busy seat's turn.
#[derive(Clone, Debug, PartialEq)]
pub struct QueuedSeatMessageInfo {
    pub run: RunId,
    pub message: Message,
    /// Typed by the user, so only the user's messages can be taken back; others come from a
    /// teammate or Hull and carry their sender in the message.
    pub from_user: bool,
    /// The seat reads it at its next model call. Only a message the user queued waits for a turn.
    pub steering: bool,
}

/// A message the user typed, not one a teammate or Hull handed to the seat.
fn from_user(queued: &crate::QueuedSeatMessage) -> bool {
    queued
        .pending_message
        .as_ref()
        .is_none_or(hull_store::PendingMessage::typed_by_user)
}

/// Tells a message that never reached its seat's turn that it was withdrawn.
fn withdraw(queued: crate::QueuedSeatMessage) {
    drop(queued.started.send(Err(RuntimeError::RunNotActive)));
    drop(queued.completion.send(Err(RuntimeError::RunNotActive)));
}

struct SeatMessageRun {
    input: DeliverSeatMessageInput,
    pending_message: Option<hull_store::PendingMessage>,
    started: oneshot::Sender<Result<RunAdmitted, RuntimeError>>,
    completion: oneshot::Sender<Result<(), RuntimeError>>,
    submission: Option<oneshot::Sender<Result<(), RuntimeError>>>,
}

impl Runtime {
    /// Sends a user's message to a seat. A busy seat's message is saved and waits.
    ///
    /// # Errors
    /// Returns an error if input is invalid or Runtime is shutting down.
    pub async fn send_to_seat(
        &self,
        input: DeliverSeatMessageInput,
    ) -> Result<RunHandle, RuntimeError> {
        // Hull's own follow-ups carry a sender; only the user's message reorders the projects.
        let project = input
            .project()
            .filter(|_| input.message.sender_label().is_none());
        let handle = self.send_saved_message(input, None).await?;
        if let Some(project) = project {
            self.note_user_message(project).await;
        }
        Ok(handle)
    }

    /// Records that the user sent this project a message, refreshing project-list order.
    pub(crate) async fn note_user_message(&self, project: ProjectId) {
        match self
            .store_call(move |store| store.move_project_to_top(project))
            .await
        {
            Ok(true) => drop(self.inner.changes.send(crate::RuntimeChange::Data {
                project: None,
                decision: None,
            })),
            Ok(false) => {}
            // The message is already on its way, so only the order is stale.
            Err(error) => tracing::warn!(%error, "could not move the project to the top"),
        }
    }

    pub(crate) async fn send_saved_message(
        &self,
        mut input: DeliverSeatMessageInput,
        pending_message: Option<hull_store::PendingMessage>,
    ) -> Result<RunHandle, RuntimeError> {
        let project = input.project();
        if project.is_none() != (input.seat == self.hull_seat_id())
            || input.message.role() != Role::User
            || input.message.content().is_empty()
            || input.message.content().iter().any(|block| match block {
                hull_core::ContentBlock::Text { text } => text.trim().is_empty(),
                hull_core::ContentBlock::Image { .. } | hull_core::ContentBlock::File { .. } => {
                    false
                }
                _ => true,
            })
        {
            return Err(RuntimeError::InvalidSeatMessage);
        }
        if project.is_none() {
            self.expand_host_command(&mut input).await?;
        } else if let Some(project) = project {
            self.prepare_seat_project(project).await?;
        }
        // A saved message keeps the context it was saved with; one from before contexts has none.
        if pending_message.is_none()
            && let Some(context) = self.message_path_context(project, input.seat).await
        {
            input.message = input.message.with_path_context(context);
        }
        self.deliver_seat_message_inner(input, pending_message)
            .await
    }

    async fn expand_host_command(
        &self,
        input: &mut DeliverSeatMessageInput,
    ) -> Result<(), RuntimeError> {
        let Some((text, attachments)) =
            crate::message_helpers::typed_text_with_attachments(input.message.content())
        else {
            return Ok(());
        };
        if !text.trim_start().starts_with('/') {
            return Ok(());
        }
        let original = text.to_owned();
        let attachments = attachments.to_vec();
        let has_attachments = !attachments.is_empty();
        let user_root = self
            .inner
            .tools
            .get(&(None, "skill".to_owned()))
            .and_then(|registration| registration.skill_user_root.clone().flatten())
            .or_else(|| self.inner.shell_environment.user_root());
        let registry = self.host_command_registry(user_root.as_deref()).await?;
        let id = input.message.id();
        let expanded = tokio::task::spawn_blocking(move || {
            registry.expand_for_chat(&original, has_attachments)
        })
        .await
        .map_err(RuntimeError::CommandDiscoveryWorkerFailedCause)?
        .map_err(RuntimeError::CommandExpansion)?;
        if let Some(expanded) = expanded {
            input.message = expanded.into_message(id, attachments);
        }
        Ok(())
    }

    /// Stops a queued or active seat message. Returns false while admission is still in flight
    /// or the message has already finished. Subscribe to admission before calling to retry the
    /// in-flight case without dropping its generation future.
    ///
    /// # Errors
    /// Returns an error if cancellation cannot be persisted or queue bookkeeping fails.
    pub async fn cancel_seat_message(&self, run: RunId) -> Result<bool, RuntimeError> {
        // This also keeps the queue from claiming the message while its durable copy is removed.
        let _submission = self.inner.seat_submission_gate.lock().await;
        let queued = {
            let active = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            if active.contains_key(&run) {
                None
            } else {
                let Some(saved) = self.queued_pending_message_id(run, false)? else {
                    return Ok(false);
                };
                Some(saved)
            }
        };
        if let Some(saved) = queued {
            if let Some(id) = saved {
                self.store_call(move |store| store.delete_pending_message(id))
                    .await?;
            }
            let queued = self
                .remove_queued_seat_message(run, false)?
                .ok_or(RuntimeError::StoreWorkerFailed)?;
            withdraw(queued);
            return Ok(true);
        }
        drop(_submission);
        match self.cancel(run).await {
            Ok(_) => Ok(true),
            Err(RuntimeError::RunNotActive) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The messages waiting for a busy seat's turn, in the order the seat will read them.
    ///
    /// # Errors
    /// Returns an error if queue bookkeeping fails.
    pub fn queued_seat_messages(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Vec<QueuedSeatMessageInfo>, RuntimeError> {
        let queues = self
            .inner
            .queued_seat_messages
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        Ok(queues
            .get(&(project, seat))
            .into_iter()
            .flat_map(|queue| &queue.messages)
            // Results, answers and routine runs wait without being messages anyone sent.
            .filter(|queued| {
                queued
                    .pending_message
                    .as_ref()
                    .is_none_or(|pending| pending.context.is_none())
            })
            .map(|queued| QueuedSeatMessageInfo {
                run: queued.input.execution.run,
                message: queued.input.message.clone(),
                from_user: from_user(queued),
                steering: queued.input.steer_busy
                    || queued
                        .pending_message
                        .as_ref()
                        .is_some_and(|pending| !pending.typed_by_user()),
            })
            .collect())
    }

    /// Takes back a message the user sent while its seat was busy, before the seat reads it, and
    /// returns it. The seat carries on with its other queued messages in order. Returns None once
    /// the seat has claimed the message or for a message a teammate sent, and never touches a
    /// running turn.
    ///
    /// # Errors
    /// Returns an error if queue bookkeeping fails or its saved copy cannot be deleted.
    pub async fn take_back_seat_message(
        &self,
        run: RunId,
    ) -> Result<Option<Message>, RuntimeError> {
        // The queue's lock is also what the seat holds to claim its next message, so exactly one
        // of the two wins.
        let _submission = self.inner.seat_submission_gate.lock().await;
        let queued = {
            let queues = self
                .inner
                .queued_seat_messages
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            queues.iter().find_map(|(key, queue)| {
                queue
                    .messages
                    .iter()
                    .find(|queued| queued.input.execution.run == run && from_user(queued))
                    .map(|queued| {
                        (
                            *key,
                            queued.pending_message.as_ref().map(|pending| pending.id),
                            queued.input.message.clone(),
                        )
                    })
            })
        };
        let Some(((_, seat), saved, message)) = queued else {
            return Ok(None);
        };
        let text = message
            .display_text()
            .map(str::to_owned)
            .unwrap_or_else(|| {
                message
                    .content()
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect()
            });
        self.store_call(move |store| store.take_back_into_composer_draft(saved, seat, &text))
            .await?;
        let queued = self
            .remove_queued_seat_message(run, true)?
            .ok_or(RuntimeError::StoreWorkerFailed)?;
        let message = queued.input.message.clone();
        withdraw(queued);
        Ok(Some(message))
    }

    /// Lets the user steer a message they queued into whichever turn makes the seat's next model
    /// call. Returns false once the seat has read it.
    ///
    /// # Errors
    /// Returns an error if queue bookkeeping fails.
    pub async fn steer_queued_seat_message(&self, run: RunId) -> Result<bool, RuntimeError> {
        let key = {
            let mut queues = self
                .inner
                .queued_seat_messages
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let Some((key, queued)) = queues.iter_mut().find_map(|(key, queue)| {
                queue
                    .messages
                    .iter_mut()
                    .find(|queued| queued.input.execution.run == run)
                    .map(|queued| (*key, queued))
            }) else {
                return Ok(false);
            };
            if queued.input.steer_busy || queued.pending_message.is_none() || !from_user(queued) {
                return Ok(false);
            }
            queued.input.steer_busy = true;
            key
        };
        self.seat_queue_changed(key, run);
        self.start_side_reply(run);
        Ok(true)
    }

    pub(crate) async fn claim_steered_messages(
        &self,
        run: RunId,
        key: crate::SeatKey,
        incoming: &[Message],
    ) -> Result<Vec<Message>, RuntimeError> {
        let _submission = self.inner.seat_submission_gate.lock().await;
        let incoming = incoming
            .iter()
            .map(Message::id)
            .collect::<std::collections::HashSet<_>>();
        let consumed = self
            .inner
            .queued_seat_messages
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&key)
            .into_iter()
            .flat_map(|queue| &queue.messages)
            .filter(|queued| {
                queued
                    .pending_message
                    .as_ref()
                    .is_some_and(|pending| incoming.contains(&pending.id))
            })
            .map(|queued| queued.input.execution.run)
            .collect::<Vec<_>>();
        for queued_run in consumed {
            let queued = self
                .remove_queued_seat_message(queued_run, false)?
                .ok_or(RuntimeError::StoreWorkerFailed)?;
            drop(queued.started.send(Err(RuntimeError::RunSteered)));
            drop(queued.completion.send(Err(RuntimeError::RunSteered)));
        }
        let selected = self
            .inner
            .queued_seat_messages
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&key)
            .into_iter()
            .flat_map(|queue| &queue.messages)
            .filter(|queued| queued.input.steer_busy)
            // Later messages wait behind one being answered.
            .take_while(|queued| !queued.replying)
            .map(|queued| (queued.input.execution.run, queued.input.message.clone()))
            .collect::<Vec<_>>();
        let mut claimed = Vec::with_capacity(selected.len());
        for (queued_run, message) in selected {
            let message = self
                .store_call(move |store| store.claim_queued_user_message(run, &message))
                .await?;
            self.settle_steered_message(queued_run)?;
            claimed.push(message);
        }
        Ok(claimed)
    }

    /// Takes a user message the running turn has read off the queue.
    pub(crate) fn settle_steered_message(&self, run: RunId) -> Result<(), RuntimeError> {
        let queued = self
            .remove_queued_seat_message(run, true)?
            .ok_or(RuntimeError::StoreWorkerFailed)?;
        drop(queued.started.send(Err(RuntimeError::RunSteered)));
        drop(queued.completion.send(Err(RuntimeError::RunSteered)));
        Ok(())
    }

    /// Resolves once something a busy seat would read at its next model call is waiting.
    pub(crate) async fn message_waiting(&self, run: RunId, (project, owner): crate::SeatKey) {
        let mut changes = self.inner.changes.subscribe();
        loop {
            let steered = self.inner.queued_seat_messages.lock().is_ok_and(|queues| {
                queues.get(&(project, owner)).is_some_and(|queue| {
                    queue
                        .messages
                        .iter()
                        .any(|queued| queued.input.steer_busy && !queued.replying)
                })
            });
            if steered || self.has_side_reply((project, owner)) {
                return;
            }
            match self
                .store_call(move |store| store.has_waiting_messages(run))
                .await
            {
                Ok(true) => return,
                Ok(false) => {}
                Err(error) => tracing::warn!(%error, "waiting messages could not be read"),
            }
            loop {
                match changes.recv().await {
                    Ok(
                        crate::RuntimeChange::Tools { .. }
                        | crate::RuntimeChange::Transcript(_)
                        | crate::RuntimeChange::Todo { .. }
                        | crate::RuntimeChange::Settled,
                    ) => {}
                    Ok(crate::RuntimeChange::Run(change)) if change.owner != owner => {}
                    Ok(crate::RuntimeChange::Data {
                        project: Some(changed),
                        ..
                    }) if project.is_some_and(|project| project != changed) => {}
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        return std::future::pending().await;
                    }
                }
            }
        }
    }

    fn queued_pending_message_id(
        &self,
        run: RunId,
        user_only: bool,
    ) -> Result<Option<Option<hull_core::MessageId>>, RuntimeError> {
        let queues = self
            .inner
            .queued_seat_messages
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        Ok(queues.values().find_map(|queue| {
            queue
                .messages
                .iter()
                .find(|message| {
                    message.input.execution.run == run && (!user_only || from_user(message))
                })
                .map(|message| message.pending_message.as_ref().map(|pending| pending.id))
        }))
    }

    fn remove_queued_seat_message(
        &self,
        run: RunId,
        user_only: bool,
    ) -> Result<Option<crate::QueuedSeatMessage>, RuntimeError> {
        let mut queues = self
            .inner
            .queued_seat_messages
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        let removed = queues.iter_mut().find_map(|(key, queue)| {
            let position = queue.messages.iter().position(|message| {
                message.input.execution.run == run && (!user_only || from_user(message))
            })?;
            Some((*key, queue.messages.remove(position)?))
        });
        drop(queues);
        Ok(removed.map(|(key, queued)| {
            self.seat_queue_changed(key, run);
            queued
        }))
    }

    /// Asks views to reread a seat's waiting messages after one joins, changes or leaves them.
    pub(crate) fn seat_queue_changed(&self, (project, owner): crate::SeatKey, run: RunId) {
        drop(
            self.inner
                .changes
                .send(crate::RuntimeChange::Run(crate::RunChange {
                    project,
                    owner,
                    run,
                    state: None,
                })),
        );
    }

    /// Stops a project's whole team: drops every message waiting for its seats, including saved
    /// ones that would otherwise be delivered after a relaunch, and cancels every active run.
    /// Cancelled runs end as Cancelled and nothing starts again until someone sends a new message.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down or a cancellation cannot be persisted.
    pub async fn stop_project(&self, project: ProjectId) -> Result<(), RuntimeError> {
        self.stop_project_seats(project, None, Commands::Stop).await
    }

    /// Stops one project seat the way [`Runtime::stop_project`] stops a team, so its next waiting
    /// message does not start in place of the cancelled run. Commands it left running, such as a
    /// server, keep running without waking it.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down or a cancellation cannot be persisted.
    pub async fn stop_seat(&self, project: ProjectId, seat: SeatId) -> Result<(), RuntimeError> {
        self.stop_project_seats(project, Some(seat), Commands::Keep)
            .await
    }

    /// The user's delete: stops the mission's runs and waiting messages, removes it, then tells
    /// whoever outside it asked for its unfinished work.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down, a run cannot be stopped, or the Store refuses
    /// the removal. The mission is then still there.
    pub async fn delete_mission(
        &self,
        project: ProjectId,
        mission: hull_core::MissionId,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        // A stopped run may have started another one in the mission, so look again after each pass.
        loop {
            let submission = self.inner.seat_submission_gate.lock().await;
            self.store_call(move |store| store.answer_requests_into_mission(project, mission))
                .await?;
            let tasks = self
                .store_call(move |store| store.project_mission_snapshot(project))
                .await?
                .missions
                .into_iter()
                .filter(|candidate| candidate.id == mission)
                .flat_map(|candidate| candidate.tasks)
                .map(|task| task.id)
                .collect::<Vec<_>>();
            let in_mission = |task: Option<TaskId>| task.is_some_and(|task| tasks.contains(&task));
            let mut dropped = Vec::new();
            for queue in self
                .inner
                .queued_seat_messages
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .values_mut()
            {
                let (gone, kept) = std::mem::take(&mut queue.messages)
                    .into_iter()
                    .partition::<Vec<_>, _>(|queued| {
                        in_mission(queued.input.execution.work.map(|(_, task)| task))
                    });
                queue.messages = kept.into_iter().collect();
                if !gone.is_empty() {
                    queue.changed.notify_one();
                }
                dropped.extend(gone);
            }
            dropped.into_iter().for_each(withdraw);
            let active = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .iter()
                .filter(|(_, run)| in_mission(run.task))
                .map(|(id, _)| *id)
                .collect::<Vec<_>>();
            // A background command outlives its run and would wake the seat for a deleted task.
            let mut waiting = Vec::new();
            for (command, run) in self.inner.shell_tasks.unstopped_commands(project) {
                let id = command.clone();
                let task = self
                    .store_call(move |store| store.command_task(&id, run))
                    .await?;
                if in_mission(task) {
                    waiting.push(command);
                }
            }
            if active.is_empty() && waiting.is_empty() {
                self.store_change_with_team_definition(
                    project,
                    Some(project),
                    None,
                    move |store| store.delete_mission(project, mission),
                )
                .await?;
                drop(submission);
                self.send_owed_replies(Some(project)).await;
                return Ok(());
            }
            drop(submission);
            self.inner.shell_tasks.stop_commands(&waiting).await;
            for result in
                futures_util::future::join_all(active.iter().map(|run| self.cancel(*run))).await
            {
                match result {
                    Ok(()) | Err(RuntimeError::RunNotActive) => {}
                    Err(error) => return Err(error),
                }
            }
        }
    }

    pub(crate) async fn stop_project_seats(
        &self,
        project: ProjectId,
        seat: Option<SeatId>,
        commands: Commands,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let matches = |run_project: Option<ProjectId>, owner: SeatId| {
            run_project == Some(project) && seat.is_none_or(|seat| seat == owner)
        };
        // A run cancelled in one pass may already have sent a message that starts another seat,
        // so repeat until a pass finds nothing left to stop. Each pass also cancels the tasks of
        // the runs the previous pass cancelled, so stopped work does not read as waiting to start.
        let mut stopped_tasks = Vec::new();
        // What there was to lose, so only what really stopped is announced.
        let mut open = Vec::new();
        let mut command_owners = std::collections::BTreeSet::new();
        let mut interrupted = std::collections::BTreeSet::new();
        self.discard_side_replies(|(run_project, owner)| matches(run_project, owner));
        loop {
            open.extend(
                self.store_call(move |store| store.open_requests(Some(project), seat))
                    .await?,
            );
            match commands {
                Commands::Keep => {
                    command_owners.extend(self.inner.shell_tasks.silence(matches).await)
                }
                Commands::Stop => command_owners.extend(
                    self.inner
                        .shell_tasks
                        .stop_scope(matches)
                        .await
                        .into_iter()
                        .map(|(_, owner)| owner),
                ),
            }
            let tasks = std::mem::take(&mut stopped_tasks);
            let stopped = self
                .store_change(Some(project), None, move |store| {
                    store.stop_pending_seat_work(project, seat, &tasks)
                })
                .await?;
            let mut dropped = Vec::new();
            let submission = self.inner.seat_submission_gate.lock().await;
            {
                let mut queues = self
                    .inner
                    .queued_seat_messages
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                for (key, queue) in queues.iter_mut() {
                    if matches(key.0, key.1) {
                        dropped.extend(queue.messages.drain(..));
                        // The queue's worker removes the empty queue once the seat is idle.
                        queue.changed.notify_one();
                    }
                }
            }
            let dropped_count = dropped.len();
            for queued in dropped {
                stopped_tasks.extend(queued.input.execution.work.map(|(_, task)| task));
                withdraw(queued);
            }
            let active = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .iter()
                .filter(|(_, run)| matches(run.project, run.owner))
                .map(|(id, run)| {
                    interrupted.insert(run.owner);
                    stopped_tasks.extend(run.task);
                    *id
                })
                .collect::<Vec<_>>();
            drop(submission);
            for result in
                futures_util::future::join_all(active.iter().map(|run| self.cancel(*run))).await
            {
                match result {
                    Ok(()) | Err(RuntimeError::RunNotActive) => {}
                    Err(error) => return Err(error),
                }
            }
            if stopped == 0 && dropped_count == 0 && active.is_empty() && stopped_tasks.is_empty() {
                // Work that waited on a queued request has its answer now, with no run to send it.
                self.send_owed_replies(Some(project)).await;
                self.tell_stopped(Some(project), open, command_owners, interrupted, commands)
                    .await;
                return Ok(());
            }
        }
    }

    async fn deliver_seat_message_inner(
        &self,
        mut input: DeliverSeatMessageInput,
        pending_message: Option<hull_store::PendingMessage>,
    ) -> Result<RunHandle, RuntimeError> {
        let operation = self.begin_public_operation()?;
        let _submission = self.inner.seat_submission_gate.lock().await;
        input.execution.max_output_tokens = None;
        let run = input.execution.run;
        if let Some(id) = pending_message
            .as_ref()
            .filter(|pending| !pending.typed_by_user())
            .map(|pending| pending.id)
            && !self
                .store_call(move |store| store.pending_message_is_unclaimed(id))
                .await?
        {
            return Err(RuntimeError::RunSteered);
        }
        if let Some(pending) = &pending_message
            && self
                .inner
                .queued_seat_messages
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .get(&(input.project(), input.seat))
                .is_some_and(|queue| {
                    queue
                        .messages
                        .iter()
                        .any(|queued| queued.input.message.id() == pending.id)
                })
        {
            return Err(RuntimeError::RunSteered);
        }
        // A message that must wait is saved first, so a crash leaves it for the next launch.
        let mut pending_message = match pending_message {
            None if self.seat_is_busy((input.project(), input.seat))? => {
                Some(self.save_user_message(&input).await?)
            }
            saved => saved,
        };
        let mut input = Some(input);
        if let Some(queued) =
            self.queue_seat_message_if_busy(&mut input, &mut pending_message, &operation)?
        {
            self.start_side_reply(run);
            return Ok(queued);
        }
        self.submit_seat_message(
            input.ok_or(RuntimeError::StoreWorkerFailed)?,
            pending_message,
            operation,
        )
        .await
    }

    /// Whether a message sent to the seat now waits for its turn: it is running, compacting or
    /// already has messages waiting.
    ///
    /// # Errors
    /// Returns an error if queue bookkeeping fails.
    pub fn seat_is_busy(&self, key: (Option<ProjectId>, SeatId)) -> Result<bool, RuntimeError> {
        if self.compaction(key.1) == Some(crate::CompactionKind::Manual) {
            return Ok(true);
        }
        let active = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        let queues = self
            .inner
            .queued_seat_messages
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        Ok(queues.contains_key(&key)
            || active
                .values()
                .any(|active| active.project == key.0 && active.owner == key.1))
    }

    /// Saves the user's message with its files; it is dropped when the seat reads it.
    async fn save_user_message(
        &self,
        input: &DeliverSeatMessageInput,
    ) -> Result<hull_store::PendingMessage, RuntimeError> {
        let message = &input.message;
        let text = message
            .content()
            .iter()
            .filter_map(|block| match block {
                hull_core::ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let pending = hull_store::PendingMessage {
            id: message.id(),
            seat: input.seat,
            work: input
                .execution
                .work
                .map(|(scope, task)| (scope.project(), task)),
            from_seat: input.seat,
            text,
            display_text: None,
            created_at: hull_core::Timestamp::now(),
            user_message: Some(message.clone()),
            context: None,
        };
        let saved = pending.clone();
        self.store_change(input.project(), None, move |store| {
            store.insert_pending_message(&saved, None)
        })
        .await?;
        Ok(pending)
    }

    fn queue_seat_message_if_busy(
        &self,
        input: &mut Option<DeliverSeatMessageInput>,
        pending_message: &mut Option<hull_store::PendingMessage>,
        operation: &tokio_util::task::task_tracker::TaskTrackerToken,
    ) -> Result<Option<RunHandle>, RuntimeError> {
        let input_ref = input.as_ref().ok_or(RuntimeError::StoreWorkerFailed)?;
        let run = input_ref.execution.run;
        let key = (input_ref.project(), input_ref.seat);
        let compacting = self.compaction(key.1) == Some(crate::CompactionKind::Manual);
        let active = self.inner.active.lock().map_err(|_| {
            RuntimeError::from_store(hull_store::StoreError::Persistence(
                hull_store::PersistenceError::Poisoned,
            ))
        })?;
        let mut queues = self.inner.queued_seat_messages.lock().map_err(|_| {
            RuntimeError::from_store(hull_store::StoreError::Persistence(
                hull_store::PersistenceError::Poisoned,
            ))
        })?;
        let seat_is_active = compacting
            || active
                .values()
                .any(|active| active.project == key.0 && active.owner == key.1);
        if !seat_is_active && !queues.contains_key(&key) {
            return Ok(None);
        }
        let (started, started_receiver) = oneshot::channel();
        let (completion, completion_receiver) = oneshot::channel();
        let queue = queues
            .entry(key)
            .or_insert_with(|| crate::QueuedSeatMessages {
                messages: VecDeque::new(),
                worker_running: false,
                changed: Arc::new(tokio::sync::Notify::new()),
            });
        let queued = crate::QueuedSeatMessage {
            input: input.take().ok_or(RuntimeError::StoreWorkerFailed)?,
            pending_message: pending_message.take(),
            started,
            completion,
            replying: false,
            urgent: false,
        };
        // The user's message goes ahead of teammates' ordinary ones.
        let position = from_user(&queued)
            .then(|| {
                queue
                    .messages
                    .iter()
                    .position(|waiting| !waiting.urgent && !from_user(waiting))
            })
            .flatten()
            .unwrap_or(queue.messages.len());
        queue.messages.insert(position, queued);
        let start_worker = !std::mem::replace(&mut queue.worker_running, true);
        drop(queues);
        drop(active);
        self.seat_queue_changed(key, run);
        if start_worker {
            let runtime = self.clone();
            let operation = operation.clone();
            tokio::spawn(async move {
                // Keep shutdown from closing Store between queued turns, including
                // the gap before a queued generation installs its reservation.
                let _operation = operation;
                runtime.drain_queued_seat_messages(key).await;
            });
        }
        Ok(Some(RunHandle {
            queued: true,
            admitted: started_receiver,
            completion: completion_receiver,
        }))
    }

    async fn submit_seat_message(
        &self,
        input: DeliverSeatMessageInput,
        pending_message: Option<hull_store::PendingMessage>,
        operation: tokio_util::task::task_tracker::TaskTrackerToken,
    ) -> Result<RunHandle, RuntimeError> {
        let (started, started_receiver) = oneshot::channel();
        let (completion, completion_receiver) = oneshot::channel();
        let (submission, mut submission_receiver) = oneshot::channel();
        let runtime = self.clone();
        let mut generation = Box::pin(async move {
            let _operation = operation;
            runtime
                .run_seat_message(SeatMessageRun {
                    input,
                    pending_message,
                    started,
                    completion,
                    submission: Some(submission),
                })
                .await;
        });
        let continue_in_background = tokio::select! {
            result = &mut submission_receiver => {
                result.map_err(|_| RuntimeError::StoreWorkerFailed)??;
                true
            }
            () = &mut generation => {
                submission_receiver
                    .await
                    .map_err(|_| RuntimeError::StoreWorkerFailed)??;
                false
            }
        };
        if continue_in_background {
            tokio::spawn(generation);
        }
        Ok(RunHandle {
            queued: false,
            admitted: started_receiver,
            completion: completion_receiver,
        })
    }

    pub(super) async fn drain_queued_seat_messages(&self, key: crate::SeatKey) {
        loop {
            let changed = match self.inner.queued_seat_messages.lock() {
                Ok(queues) => queues.get(&key).map(|queue| queue.changed.clone()),
                Err(_) => return,
            };
            let Some(changed) = changed else {
                return;
            };
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let seat_is_active = self.compaction(key.1) == Some(crate::CompactionKind::Manual)
                || match self.inner.active.lock() {
                    Ok(active) => active
                        .values()
                        .any(|active| active.project == key.0 && active.owner == key.1),
                    Err(_) => return,
                };
            if seat_is_active {
                notified.await;
                continue;
            }

            let _submission = self.inner.seat_submission_gate.lock().await;
            // Waiting messages are saved, so the next launch reads them.
            if self.is_quitting() {
                return;
            }
            let queued = match self.inner.queued_seat_messages.lock() {
                Ok(mut queues) => {
                    let Some(queue) = queues.get_mut(&key) else {
                        return;
                    };
                    if let Some(queued) = queue.messages.pop_front() {
                        Some(queued)
                    } else {
                        queues.remove(&key);
                        None
                    }
                }
                Err(_) => return,
            };
            let Some(queued) = queued else {
                drop(_submission);
                self.follow_up_side_replies(key).await;
                return;
            };
            // A reply consumed with an earlier one leaves the queue without starting a run.
            self.seat_queue_changed(key, queued.input.execution.run);
            self.run_queued_seat_message(queued, _submission).await;
        }
    }

    pub(super) async fn run_queued_seat_message(
        &self,
        queued: crate::QueuedSeatMessage,
        submission_guard: tokio::sync::MutexGuard<'_, ()>,
    ) {
        let crate::QueuedSeatMessage {
            input,
            pending_message,
            started,
            completion,
            replying: _,
            urgent: _,
        } = queued;
        let (submission, mut receipt) = oneshot::channel();
        let mut run = Box::pin(self.run_seat_message(SeatMessageRun {
            input,
            pending_message,
            started,
            completion,
            submission: Some(submission),
        }));
        tokio::select! {
            _ = &mut run => {}
            _ = &mut receipt => {
                drop(submission_guard);
                run.await;
                return;
            }
        }
        drop(submission_guard);
    }

    async fn run_seat_message(&self, request: SeatMessageRun) {
        let SeatMessageRun {
            input,
            pending_message,
            started,
            completion,
            submission,
        } = request;
        let (admission_sender, mut admission) = oneshot::channel();
        if input.seat == self.hull_seat_id()
            && pending_message
                .as_ref()
                .is_some_and(|message| message.from_seat != input.seat)
        {
            // Another turn may already have read this reply.
            let id = input.message.id();
            match self
                .store_call(move |store| store.pending_message_is_unclaimed(id))
                .await
            {
                Ok(true) => {}
                Ok(false) => {
                    if let Some(receipt) = submission {
                        drop(receipt.send(Ok(())));
                    }
                    drop(started.send(Err(RuntimeError::RunNotActive)));
                    return;
                }
                Err(error) => {
                    drop(started.send(Err(error)));
                    return;
                }
            }
        }
        let execution = input.execution;
        let generation = self.generate_operation(crate::generation_payload::GenerateInnerInput {
            run: execution.run,
            work: execution.work,
            owner: input.seat,
            route_id: None,
            messages: vec![input.message],
            max_output_tokens: execution.max_output_tokens,
            effort: None,
            route_registry: None,
            persist_user_turn: true,
            pending_message,
            admission_receipt: Some(admission_sender),
            submission_receipt: submission,
        });
        tokio::pin!(generation);
        let mut started_sender = Some(started);
        let mut start_notified = false;
        let (result, admitted) = tokio::select! {
            result = &mut generation => (result, admission.try_recv().ok()),
            event = &mut admission => {
                if let Ok(event) = event {
                    if let Some(sender) = started_sender.take() {
                        drop(sender.send(Ok(event)));
                    }
                    start_notified = true;
                }
                (generation.await, None)
            }
        };
        if !start_notified
            && let Some(event) = admitted
            && let Some(sender) = started_sender.take()
        {
            drop(sender.send(Ok(event)));
            start_notified = true;
        }
        if !start_notified {
            if let Some(sender) = started_sender.take() {
                match result {
                    Ok(()) => drop(sender.send(Err(RuntimeError::StoreWorkerFailed))),
                    Err(error) => drop(sender.send(Err(error))),
                }
            }
            return;
        }
        // Dropped receipt receivers do not cancel generation or its cleanup.
        drop(completion.send(result));
    }
}
