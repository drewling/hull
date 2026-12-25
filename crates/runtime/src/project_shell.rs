use super::bounded_process::{ProcessRunConfig, run_bounded_process};
use super::{
    CancellationToken, ContentBlock, HashMap, PathBuf, RunContext, Runtime, ToolCall, ToolOutcome,
    shell,
};
use crate::tools::messaging::Serves;
use crate::tools::tool_error;
use std::ffi::OsString;

/// How long a foreground command may hold its seat when nothing is waiting.
const FOREGROUND_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);
/// How long a foreground command may still finish once a message is waiting for its seat.
const MOVE_GRACE: std::time::Duration = std::time::Duration::from_secs(2);
const MOVED_NOTE: &str = "A message is waiting for you, so this command moved to the background and is still running. Handle the message, then end your turn. Hull will send the exit code and output once. Do not rerun, poll or read for completion.";
const LIMIT_NOTE: &str = "This command ran for two minutes, so it moved to the background and is still running. Go on with other work, or end your turn. Hull will send the exit code and output once. Do not rerun, poll or read for completion. If it has already done its work and will not exit, such as a server, cancel it.";

enum ForegroundWait {
    Finished(ToolOutcome),
    /// It runs on in the background and wakes the seat when it exits. Carries what to tell the model.
    Moved(&'static str),
}

#[derive(Default)]
struct ShellCompletionDelivery {
    saved: bool,
    retry: Vec<String>,
}

/// Background commands from one run. A saved batch supersedes its individual reservations.
#[derive(Clone, Default)]
pub struct ShellActivity {
    pub running: std::collections::HashSet<String>,
    pub results: Vec<hull_core::ToolResult>,
}

impl Runtime {
    /// The chat shows a shell wake on its original calls. Providers still see a user
    /// continuation because the calls belong to an earlier turn.
    pub async fn shell_activity(
        &self,
        project: Option<hull_core::ProjectId>,
        run: hull_core::RunId,
    ) -> Result<ShellActivity, crate::RuntimeError> {
        #[derive(serde::Deserialize)]
        struct Batch {
            results: Vec<Completion>,
        }
        #[derive(serde::Deserialize)]
        struct Completion {
            call_id: hull_core::ToolCallId,
            result: serde_json::Value,
        }
        self.store_call(move |store| {
            let mut activity = ShellActivity::default();
            for (task, context) in store.shell_activity(project, run)? {
                let Some(context) = context else {
                    activity.running.insert(task);
                    continue;
                };
                let batch: Batch = serde_json::from_str(&context)?;
                for entry in batch.results {
                    let result = entry.result;
                    let page = ToolOutcome::Success {
                        content: vec![ContentBlock::Text {
                            text: result.to_string(),
                        }],
                    };
                    let outcome = match result["status"].as_str() {
                        Some("completed") => page,
                        Some("cancelled") => ToolOutcome::Cancelled,
                        Some("denied") => ToolOutcome::Denied {
                            reason: result["detail"]
                                .as_str()
                                .unwrap_or("Command denied")
                                .to_owned(),
                        },
                        Some("failed") => foreground_outcome(
                            ToolOutcome::Error {
                                code: "shell_failed".into(),
                                message: result["detail"]
                                    .as_str()
                                    .unwrap_or("Command failed")
                                    .to_owned(),
                            },
                            page,
                        ),
                        _ => {
                            return Err(hull_store::StoreError::Persistence(
                                hull_store::PersistenceError::MalformedRecord,
                            ));
                        }
                    };
                    activity
                        .results
                        .push(hull_core::ToolResult::new(entry.call_id, outcome));
                }
            }
            Ok(activity)
        })
        .await
    }

    #[expect(
        clippy::too_many_lines,
        reason = "The run, start, read and cancel actions share one tool-dispatch boundary and reuse the same run-scoped access context."
    )]
    pub(super) async fn execute_project_shell(
        &self,
        selection: (
            Option<PathBuf>,
            Option<hull_core::ProjectId>,
            super::bounded_process::ProcessAuthority,
        ),
        context: &RunContext,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        let arguments = call.arguments();
        let action = arguments
            .get("action")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("run");
        let (root, project, authority) = selection;
        match action {
            "run" | "start" => {
                let Some(command) = arguments.get("command").and_then(serde_json::Value::as_str)
                else {
                    return ToolOutcome::Error {
                        code: "invalid_shell_action".into(),
                        message: format!("{action} requires a command"),
                    };
                };
                let Some(root) = root else {
                    return ToolOutcome::Error {
                        code: "project_root_unavailable".into(),
                        message: "project root could not be resolved".into(),
                    };
                };
                let Some(environment) = self
                    .inner
                    .shell_environment
                    .wait_for_capture(&cancellation)
                    .await
                else {
                    if cancellation.is_cancelled() {
                        return ToolOutcome::Cancelled;
                    }
                    return ToolOutcome::Error {
                        code: "shell_environment_unavailable".into(),
                        message: "Login shell environment is unavailable; command was not started."
                            .into(),
                    };
                };
                let mut environment = environment.values;
                let secrets = match project.filter(|project| context.project() == Some(*project)) {
                    Some(project) => {
                        match self
                            .blocking_call(move || crate::project_secrets::load(project))
                            .await
                        {
                            Ok(secrets) => secrets,
                            Err(_) => {
                                return ToolOutcome::Error {
                                    code: "project_secrets_unavailable".into(),
                                    message: "Project secrets could not be read; command was not started."
                                        .into(),
                                };
                            }
                        }
                    }
                    None => Default::default(),
                };
                let redactions = secrets.values().cloned().collect::<Vec<_>>();
                environment.extend(
                    secrets
                        .into_iter()
                        .map(|(name, value)| (OsString::from(name), OsString::from(value))),
                );
                let timeout = project_shell_timeout_seconds(arguments);
                if cancellation.is_cancelled() {
                    return ToolOutcome::Cancelled;
                }
                let Ok(Ok(output)) = tokio::task::spawn_blocking(tempfile::tempfile).await else {
                    return ToolOutcome::Error {
                        code: "shell_task_unavailable".into(),
                        message:
                            "shell output storage could not be created; command was not started"
                                .into(),
                    };
                };
                if cancellation.is_cancelled() {
                    return ToolOutcome::Cancelled;
                }
                let wake = action == "start"
                    && arguments
                        .get("wake_on_exit")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                // A background command is for one request, which then waits for it.
                let named = arguments
                    .get("on_behalf_of")
                    .and_then(serde_json::Value::as_str);
                let serves = if context.project().is_some() && (wake || named.is_some()) {
                    match self.served_request(context, named).await {
                        Ok(serves) => serves,
                        Err(refused) => return refused,
                    }
                } else {
                    None
                };
                let manager = self.inner.shell_tasks.clone();
                let Ok(handle) = manager.start(
                    project,
                    (context.project(), context.owner),
                    (context.run, call.id()),
                    output,
                    command,
                    wake,
                    redactions,
                ) else {
                    return ToolOutcome::Error {
                        code: "shell_task_unavailable".into(),
                        message:
                            "shell task state could not be registered; command was not started"
                                .into(),
                    };
                };
                let id = handle.id.clone();
                if wake
                    && let Err(error) = self.reserve_shell_wake(context, id.clone(), serves).await
                {
                    manager.discard_unstarted(&id);
                    return tool_error(
                        "shell_wake_unavailable",
                        format!("background command was not started: {error}"),
                    );
                }
                let foreground = action == "run";
                let (finished, finished_receiver) = tokio::sync::oneshot::channel();
                let worker_output = handle.output.clone();
                let worker_manager = manager.clone();
                let worker_context = context.clone();
                let worker_id = id.clone();
                let runtime = self.clone();
                let command = command.to_owned();
                let task_cancellation = handle.cancellation.clone();
                let join = tokio::spawn(async move {
                    let permit = if foreground {
                        Ok(None)
                    } else {
                        worker_manager
                            .acquire_active_slot(&task_cancellation)
                            .await
                            .map(Some)
                    };
                    let outcome = match permit
                        .and_then(|permit| worker_manager.mark_running(&worker_id, permit))
                    {
                        Ok(()) => {
                            run_bounded_process(
                                ProcessRunConfig {
                                    authority,
                                    root,
                                    executable: PathBuf::from("/bin/sh"),
                                    fixed_args: vec!["-c".into(), command].into(),
                                    stdin_data: None,
                                    timeout,
                                    environment,
                                    max_input_bytes: 0,
                                    max_output_bytes: 64 * 1024,
                                },
                                &worker_context,
                                task_cancellation,
                                Some(worker_output.clone()),
                            )
                            .await
                            .0
                        }
                        Err(shell::ShellTaskAdmissionError::Cancelled) => ToolOutcome::Cancelled,
                        Err(shell::ShellTaskAdmissionError::Unavailable) => ToolOutcome::Error {
                            code: "shell_task_unavailable".into(),
                            message: "shell task could not enter the running state; command was not started".into(),
                        },
                    };
                    let completion = shell_task_completion(&outcome, &worker_output);
                    let Ok(wakes) = tokio::task::spawn_blocking(move || {
                        worker_manager.finish(&worker_id, completion)
                    })
                    .await
                    else {
                        tracing::warn!("shell task completion could not be recorded");
                        return;
                    };
                    // Only a waiting `run` listens for this.
                    drop(finished.send(outcome));
                    if wakes {
                        runtime
                            .announce_shell_completions(
                                worker_context.project(),
                                worker_context.owner,
                            )
                            .await;
                    }
                });
                if manager.attach(&id, join).await.is_err() {
                    handle.cancellation.cancel();
                    if wake {
                        // The helper logs a failed cleanup; the attach failure is what this
                        // call reports.
                        let _cleanup = self.stop_shell_wake(&id).await;
                    }
                    return tool_error("shell_task_unavailable", "worker attach failed");
                }
                let mut moved_note = None;
                let outcome = if foreground {
                    let Ok(waited) = self
                        .wait_for_foreground(
                            context,
                            (&handle, serves),
                            finished_receiver,
                            &cancellation,
                        )
                        .await
                    else {
                        return tool_error(
                            "shell_task_unavailable",
                            "shell finished; output unavailable",
                        );
                    };
                    match waited {
                        ForegroundWait::Finished(ToolOutcome::Cancelled)
                            if cancellation.is_cancelled() =>
                        {
                            return ToolOutcome::Cancelled;
                        }
                        ForegroundWait::Finished(outcome) => Some(outcome),
                        ForegroundWait::Moved(note) => {
                            moved_note = Some(note);
                            None
                        }
                    }
                } else {
                    None
                };
                let owner = context.owner;
                let run = context.run;
                let read_manager = manager.clone();
                let read_id = id.clone();
                let result = tokio::task::spawn_blocking(move || {
                    read_manager.read_result(&read_id, project, owner, run)
                })
                .await
                .unwrap_or(Err(shell::ShellTaskAccessError::Unavailable));
                if let Some(outcome) = outcome {
                    return foreground_outcome(outcome, shell_task_outcome(result));
                }
                if result.is_err() {
                    handle.cancellation.cancel();
                    if let Err(error) = manager.cancel(&id, project, owner, run, false).await
                        && error != shell::ShellTaskAccessError::OutputUnavailable
                    {
                        tracing::warn!(?error, "background task cleanup could not be confirmed");
                    }
                    return shell_task_outcome(result);
                }
                let mut view = match result {
                    Ok(view) => view,
                    Err(error) => return shell_task_outcome(Err(error)),
                };
                if let Some(note) = moved_note
                    && view.status == "running"
                {
                    view.detail = Some(note.to_owned());
                } else if foreground && (view.read_to_end() || view.gap) {
                    // It finished after moving, and this call returns its result.
                    manager.result_read(&id, run);
                    if let Err(outcome) = self.stop_shell_wake(&id).await {
                        return outcome;
                    }
                }
                shell_task_outcome(Ok(view))
            }
            "read" | "cancel" => {
                let Some(id) = arguments.get("task_id").and_then(serde_json::Value::as_str) else {
                    return ToolOutcome::Error {
                        code: "invalid_shell_action".into(),
                        message: "read and cancel require a task_id".into(),
                    };
                };
                let keep_wake = match self.wake_answers_another(id, context.run).await {
                    Ok(keep_wake) => keep_wake,
                    Err(outcome) => return outcome,
                };
                let result = if action == "cancel" {
                    let result = self
                        .inner
                        .shell_tasks
                        .cancel(id, project, context.owner, context.run, keep_wake)
                        .await;
                    if result.is_ok()
                        && !keep_wake
                        && let Err(outcome) = self.stop_shell_wake(id).await
                    {
                        return outcome;
                    }
                    result
                } else {
                    let manager = self.inner.shell_tasks.clone();
                    let read_id = id.to_owned();
                    let owner = context.owner;
                    let run = context.run;
                    let after = arguments
                        .get("after_offset")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0);
                    let max_bytes = arguments
                        .get("max_bytes")
                        .and_then(serde_json::Value::as_u64)
                        .map_or(shell::MAX_READ_BYTES, |bytes| {
                            usize::try_from(bytes).unwrap_or(shell::MAX_READ_BYTES)
                        });
                    let result = tokio::task::spawn_blocking(move || {
                        let view = manager.read(&read_id, project, owner, run, after, max_bytes)?;
                        if view.read_to_end() {
                            manager.result_read(&read_id, run);
                        }
                        Ok(view)
                    })
                    .await
                    .unwrap_or(Err(shell::ShellTaskAccessError::Unavailable));
                    if result.as_ref().is_ok_and(shell::ShellTaskView::read_to_end)
                        && !keep_wake
                        && let Err(outcome) = self.stop_shell_wake(id).await
                    {
                        return outcome;
                    }
                    result
                };
                shell_task_outcome(result)
            }
            _ => ToolOutcome::Error {
                code: "invalid_shell_action".into(),
                message: "unsupported shell action".into(),
            },
        }
    }
}

impl Runtime {
    /// Durably reserves the wake that tells the run's seat when `shell_task` exits. It resumes
    /// the request `serves` names, or else the turn's own.
    async fn reserve_shell_wake(
        &self,
        context: &RunContext,
        shell_task: String,
        serves: Option<Serves>,
    ) -> Result<(), super::RuntimeError> {
        let (project, owner, source_run) = (context.project(), context.owner, context.run);
        self.store_call(move |store| {
            let not_eligible =
                || hull_store::StoreError::Run(hull_store::RunErrorKind::WakeNotEligible);
            let record = store
                .run_record(project, source_run)?
                .ok_or_else(not_eligible)?;
            if record.context.owner != owner {
                return Err(not_eligible());
            }
            let task = match serves {
                None => record.source_task_id.and_then(|_| record.context.task()),
                Some(Serves::Request(task)) => Some(task),
                Some(Serves::User) => None,
            };
            store.reserve_shell_completion_wake(project, task, owner, source_run, &shell_task)
        })
        .await
    }

    async fn wake_answers_another(
        &self,
        shell_task: &str,
        run: hull_core::RunId,
    ) -> Result<bool, ToolOutcome> {
        let id = shell_task.to_owned();
        self.store_call(move |store| store.shell_wake_answers_another(&id, run))
            .await
            .map_err(|error| {
                tracing::warn!(%error, %shell_task, "shell wake could not be read");
                tool_error(
                    "shell_wake_cleanup_failed",
                    "the command's completion wake could not be read",
                )
            })
    }

    /// Stops the wake of a command whose result was read or that was cancelled.
    async fn stop_shell_wake(&self, shell_task: &str) -> Result<(), ToolOutcome> {
        let id = shell_task.to_owned();
        self.store_call(move |store| store.stop_shell_completion_wake(&id))
            .await
            .map_err(|error| {
                tracing::warn!(%error, %shell_task, "shell wake cleanup could not be recorded");
                tool_error(
                    "shell_wake_cleanup_failed",
                    "the command's completion wake could not be cleared",
                )
            })
    }

    /// Waits for a foreground command to finish, or moves it to the background once a message is
    /// waiting for the seat or the command has run for [`FOREGROUND_LIMIT`].
    async fn wait_for_foreground(
        &self,
        context: &RunContext,
        (handle, serves): (&shell::ShellTaskHandle, Option<Serves>),
        mut finished: tokio::sync::oneshot::Receiver<ToolOutcome>,
        cancellation: &CancellationToken,
    ) -> Result<ForegroundWait, tokio::sync::oneshot::error::RecvError> {
        let limit = tokio::time::Instant::now() + FOREGROUND_LIMIT;
        let moves = tokio::select! {
            biased;
            () = cancellation.cancelled() => None,
            outcome = &mut finished => return outcome.map(ForegroundWait::Finished),
            () = tokio::time::sleep_until(limit) => Some((limit, LIMIT_NOTE)),
            // A command that is about to finish keeps its result in this call.
            () = self.message_waiting(context.run, (context.project(), context.owner)) => {
                Some((tokio::time::Instant::now() + MOVE_GRACE, MOVED_NOTE))
            }
        };
        if let Some((deadline, note)) = moves {
            tokio::select! {
                biased;
                () = cancellation.cancelled() => {}
                outcome = &mut finished => return outcome.map(ForegroundWait::Finished),
                () = tokio::time::sleep_until(deadline) => {
                    if self.inner.shell_tasks.move_to_background(&handle.id) {
                        if self
                            .reserve_shell_wake(context, handle.id.clone(), serves)
                            .await
                            .is_err()
                        {
                            handle.cancellation.cancel();
                            return finished.await.map(ForegroundWait::Finished);
                        }
                        return Ok(ForegroundWait::Moved(note));
                    }
                }
            }
        }
        if cancellation.is_cancelled() {
            handle.cancellation.cancel();
        }
        finished.await.map(ForegroundWait::Finished)
    }

    /// What a running `shell` call has printed so far and how long it has run, or `None` when
    /// the call started no command in this run. Reads the retained output file, so call it off
    /// the UI thread.
    #[must_use]
    pub fn live_shell_output(
        &self,
        run: hull_core::RunId,
        call: hull_core::ToolCallId,
    ) -> Option<shell::LiveShellOutput> {
        self.inner.shell_tasks.live_output(run, call)
    }

    /// Saves a seat's finished waking commands as one completion wake per request they serve and
    /// starts wake dispatch. The wake is due once its source run ends, so a burst of exits during
    /// a busy turn is one later turn, not one per command.
    pub(super) async fn announce_shell_completions(
        &self,
        project: Option<hull_core::ProjectId>,
        owner: hull_core::SeatId,
    ) {
        let delivery = self.deliver_shell_completions(project, owner, None).await;
        if !delivery.retry.is_empty() {
            self.retry_shell_completion_persistence(project, owner, delivery.retry);
        }
        if delivery.saved {
            self.start_shell_completion_scheduler();
        }
    }

    /// Makes one final durable-write attempt for completed shell results before Runtime destroys
    /// its retained task state. Dispatch remains disabled during shutdown.
    pub(super) async fn flush_shell_completion_persistence(
        &self,
    ) -> Result<(), crate::RuntimeError> {
        // A claim can be backed by a store write that is still in flight. Do not reclaim it here:
        // the original writer could commit after the replacement, creating two durable wakes.
        // Returning an error preserves both the runtime and the retained output for a retry.
        if self.inner.shell_tasks.has_delivery_claims() {
            tracing::error!("finished background command results are still being saved");
            return Err(crate::RuntimeError::ShellCompletionPersistenceLost);
        }
        let mut unsaved = false;
        for (project, owner) in self.inner.shell_tasks.outstanding_seats() {
            let delivery = self.deliver_shell_completions(project, owner, None).await;
            unsaved |= !delivery.retry.is_empty();
        }
        if unsaved {
            tracing::error!(
                "finished background command results could not be saved; retry saving results before shutdown"
            );
            return Err(crate::RuntimeError::ShellCompletionPersistenceLost);
        }
        Ok(())
    }

    /// Retries only the pre-dispatch durable write, with one retry chain per command. Once the
    /// wake is stored, the scheduler owns every delivery retry and busy-seat decision. Shutdown
    /// makes the final attempt and reports results that still could not be saved.
    fn retry_shell_completion_persistence(
        &self,
        project: Option<hull_core::ProjectId>,
        owner: hull_core::SeatId,
        task_ids: Vec<String>,
    ) {
        let task_ids = self.inner.shell_tasks.own_retries(task_ids);
        if task_ids.is_empty() {
            return;
        }
        let Ok(operation) = self.begin_public_operation() else {
            self.inner.shell_tasks.release_retries(&task_ids);
            return;
        };
        let runtime = self.clone();
        let shutdown = self.inner.shutdown.clone();
        drop(tokio::spawn(async move {
            let _operation = operation;
            let mut pending = task_ids;
            let mut delay = std::time::Duration::from_secs(1);
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    () = tokio::time::sleep(delay) => {},
                }
                let delivery = runtime
                    .deliver_shell_completions(project, owner, Some(&pending))
                    .await;
                if delivery.saved {
                    runtime.start_shell_completion_scheduler();
                }
                let (failed, settled) = pending
                    .into_iter()
                    .partition::<Vec<_>, _>(|id| delivery.retry.contains(id));
                runtime.inner.shell_tasks.release_retries(&settled);
                if failed.is_empty() {
                    return;
                }
                pending = failed;
                delay = (delay * 2).min(std::time::Duration::from_secs(60));
            }
            runtime.inner.shell_tasks.release_retries(&pending);
        }));
    }

    /// Starts wake dispatch only after a shell completion has been stored. Finalizing unrelated
    /// runs must not claim routine work before the app has supplied its project contexts.
    pub(super) fn start_shell_completion_scheduler(&self) {
        if self.start_routine_scheduler(None).is_ok() {
            self.inner.routine_scheduler_changed.notify_one();
        }
    }

    /// Returns whether a completion wake was made durable and the task IDs whose durable write
    /// should be retried. The worker always persists a completed result; scheduler dispatch is
    /// deliberately separate so busy seats do not lose output on process exit.
    /// Once stored, the normal wake dispatcher owns busy-seat backoff and delivery.
    async fn deliver_shell_completions(
        &self,
        project: Option<hull_core::ProjectId>,
        owner: hull_core::SeatId,
        only: Option<&[String]>,
    ) -> ShellCompletionDelivery {
        let mut completions = self.inner.shell_tasks.take_completions_for(owner, only);
        let mut saved_any = false;
        let mut retry = Vec::new();
        while let Some(completion) = completions.pop() {
            let run = completion.run;
            let mut batch = vec![completion];
            let mut other = Vec::new();
            for completion in completions.drain(..) {
                if completion.run == run {
                    batch.push(completion);
                } else {
                    other.push(completion);
                }
            }
            completions = other;
            let context = serde_json::json!({
                "kind": "shell_completion",
                "results": batch.iter().map(|completion| serde_json::json!({
                    "call_id": completion.call.to_string(),
                    "result": {
                        "task_id": completion.id, "status": completion.status,
                        "exit_code": completion.exit_code, "command": completion.command,
                        "output_bytes": completion.output_bytes, "detail": completion.detail,
                        "output": completion.output, "truncated": completion.output_truncated,
                        "output_unavailable": completion.output_unavailable,
                    }
                })).collect::<Vec<_>>(),
            })
            .to_string();
            let task_ids = batch
                .iter()
                .map(|completion| completion.id.clone())
                .collect::<Vec<_>>();
            let persisted_task_ids = task_ids.clone();
            let saved = self
                .store_call(move |store| {
                    let record =
                        store
                            .run_record(project, run)?
                            .ok_or(hull_store::StoreError::Run(
                                hull_store::RunErrorKind::WakeNotEligible,
                            ))?;
                    if record.context.owner != owner || record.context.project() != project {
                        return Err(hull_store::StoreError::Run(
                            hull_store::RunErrorKind::WakeNotEligible,
                        ));
                    }
                    store.create_shell_completion_wake_batch(
                        project,
                        owner,
                        run,
                        &persisted_task_ids,
                        &context,
                    )
                })
                .await;
            match saved {
                Ok(retained) if !retained.is_empty() => {
                    saved_any = true;
                    for task_id in &task_ids {
                        self.inner
                            .shell_tasks
                            .finish_delivery(task_id, retained.contains(task_id));
                    }
                    drop(self.inner.changes.send(crate::RuntimeChange::Data {
                        project,
                        decision: None,
                    }));
                    self.inner.routine_scheduler_changed.notify_one();
                }
                Ok(_) => {
                    // The reservation was stopped before this worker reached the store. It did
                    // not create a continuation, so settle the claim without starting dispatch.
                    for task_id in &task_ids {
                        self.inner.shell_tasks.finish_delivery(task_id, false);
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, ?task_ids, "shell completion wake could not be stored");
                    for task_id in &task_ids {
                        self.inner.shell_tasks.finish_delivery(task_id, false);
                    }
                    retry.extend(task_ids);
                }
            }
        }
        ShellCompletionDelivery {
            saved: saved_any,
            retry,
        }
    }
}

pub(super) fn validate_project_shell_arguments(
    arguments: &serde_json::Value,
) -> Result<(), super::RuntimeError> {
    let action = arguments
        .get("action")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("run");
    let timeout_is_valid = !arguments
        .as_object()
        .is_some_and(|object| object.contains_key("timeout_seconds"))
        || project_shell_timeout_seconds(arguments).is_some();
    let action_valid = match action {
        "run" | "start" => {
            arguments
                .get("command")
                .and_then(serde_json::Value::as_str)
                .is_some()
                && timeout_is_valid
                && arguments.get("task_id").is_none()
                && arguments
                    .get("wake_on_exit")
                    .is_none_or(|value| value.is_boolean() && (action == "start" || value == false))
        }
        "read" => {
            arguments
                .get("task_id")
                .and_then(serde_json::Value::as_str)
                .is_some()
                && arguments.get("timeout_seconds").is_none()
                && arguments
                    .get("after_offset")
                    .is_none_or(|value| value.as_u64().is_some())
                && arguments.get("max_bytes").is_none_or(|value| {
                    value
                        .as_u64()
                        .is_some_and(|bytes| (1..=shell::MAX_READ_BYTES as u64).contains(&bytes))
                })
        }
        "cancel" => {
            arguments
                .get("task_id")
                .and_then(serde_json::Value::as_str)
                .is_some()
                && arguments.get("timeout_seconds").is_none()
                && arguments.get("after_offset").is_none()
                && arguments.get("max_bytes").is_none()
        }
        _ => false,
    };
    if action_valid {
        Ok(())
    } else {
        Err(super::RuntimeError::InvalidToolArguments)
    }
}

pub(super) fn project_shell_environment(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut inherited: HashMap<OsString, OsString> = inherited.into_iter().collect();
    let mut path_entries = Vec::new();
    if let Some(path) = inherited.remove(OsString::from("PATH").as_os_str()) {
        path_entries
            .extend(std::env::split_paths(&path).filter(|entry| !entry.as_os_str().is_empty()));
    }
    // Keep the existing standard tool directories in addition to the captured PATH.
    let home = inherited
        .get(OsString::from("HOME").as_os_str())
        .map(PathBuf::from);
    let mut extra = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    if let Some(home) = home {
        extra.extend([".cargo/bin", ".local/bin", ".volta/bin"].map(|dir| home.join(dir)));
    }
    for directory in extra
        .into_iter()
        .filter(|directory| directory.is_dir())
        .chain(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from))
    {
        if !path_entries.contains(&directory) {
            path_entries.push(directory);
        }
    }

    let mut environment = vec![(
        OsString::from("PATH"),
        std::env::join_paths(path_entries)
            .unwrap_or_else(|_| OsString::from("/usr/bin:/bin:/usr/sbin:/sbin")),
    )];
    for name in ["HOME", "USER", "SHELL", "LANG", "TERM", "TMPDIR"] {
        if let Some(value) = inherited.remove(OsString::from(name).as_os_str()) {
            environment.push((OsString::from(name), value));
        }
    }
    environment
}

pub(super) fn project_shell_timeout_seconds(
    arguments: &serde_json::Value,
) -> Option<std::time::Duration> {
    arguments
        .get("timeout_seconds")
        .and_then(serde_json::Value::as_u64)
        .filter(|timeout| *timeout > 0)
        .map(std::time::Duration::from_secs)
}

/// Joins how a foreground command ended with its output.
fn foreground_outcome(outcome: ToolOutcome, page: ToolOutcome) -> ToolOutcome {
    match (outcome, page) {
        (ToolOutcome::Success { .. }, page) => page,
        (ToolOutcome::Error { code, message }, ToolOutcome::Success { content }) => {
            let page = content
                .into_iter()
                .find_map(|block| match block {
                    ContentBlock::Text { text } => Some(text),
                    _ => None,
                })
                .unwrap_or_default();
            ToolOutcome::Error {
                code,
                message: format!("{message}\nRetained output page: {page}"),
            }
        }
        (
            ToolOutcome::Error { code, message },
            ToolOutcome::Error {
                message: reason, ..
            },
        ) => ToolOutcome::Error {
            code,
            message: format!("{message}\n{reason}"),
        },
        (ToolOutcome::Cancelled, page @ ToolOutcome::Error { .. }) => page,
        (outcome, _) => outcome,
    }
}

fn shell_task_completion(
    outcome: &ToolOutcome,
    output: &shell::ShellTaskOutput,
) -> shell::ShellTaskCompletion {
    let (status, detail) = match outcome {
        ToolOutcome::Success { .. } => ("completed", None),
        ToolOutcome::Error { code, message } => ("failed", Some(format!("{code}: {message}"))),
        ToolOutcome::Cancelled => ("cancelled", None),
        ToolOutcome::Denied { reason } => ("denied", Some(reason.clone())),
    };
    shell::ShellTaskCompletion {
        status,
        exit_code: output.exit_code(),
        detail,
    }
}

fn shell_task_outcome(
    result: Result<shell::ShellTaskView, shell::ShellTaskAccessError>,
) -> ToolOutcome {
    match result {
        Ok(view) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: serde_json::json!({
                    "task_id": view.id,
                    "status": view.status,
                    "exit_code": view.exit_code,
                    "command": view.command,
                    "output_bytes": view.output_bytes,
                    "detail": view.detail,
                    "output": view.output,
                    "next_offset": view.next_offset,
                    "has_more": view.has_more,
                    "gap": view.gap,
                })
                .to_string(),
            }],
        },
        Err(shell::ShellTaskAccessError::Denied) => ToolOutcome::Denied {
            reason: "shell task belongs to a different project or seat generation".into(),
        },
        Err(shell::ShellTaskAccessError::OutputUnavailable) => ToolOutcome::Error {
            code: "shell_output_unavailable".into(),
            message: "shell output is incomplete; do not rerun the command".into(),
        },
        Err(shell::ShellTaskAccessError::Missing) => ToolOutcome::Error {
            code: "shell_task_not_found".into(),
            message: "no shell task has this task_id; check the id. A finished task is kept only for a while, so do not rerun a command that already ran".into(),
        },
        Err(shell::ShellTaskAccessError::Unavailable) => ToolOutcome::Error {
            code: "shell_task_unavailable".into(),
            message: "shell task state could not be read; do not rerun the command".into(),
        },
    }
}
