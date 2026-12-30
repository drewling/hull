#[cfg(unix)]
use super::HashMap;
use super::bounded_process::{ProcessRunConfig, run_bounded_process};
use super::{
    CancellationToken, ContentBlock, PathBuf, RunContext, Runtime, ToolCall, ToolOutcome, shell,
};
#[cfg(windows)]
pub(super) use crate::shell_environment::windows_shell_environment as project_shell_environment;
use crate::tools::messaging::Serves;
use crate::tools::{invalid_tool_arguments, tool_error};
use std::ffi::OsString;
use std::sync::{PoisonError, atomic::Ordering};

#[cfg(unix)]
fn shell_command(
    command: &str,
    _environment: &[(OsString, OsString)],
) -> Option<(PathBuf, Vec<String>)> {
    // bash supports process substitution; xpg_echo enables escape expansion.
    Some((
        PathBuf::from("/bin/bash"),
        vec!["-O".into(), "xpg_echo".into(), "-c".into(), command.into()],
    ))
}

#[cfg(windows)]
pub(super) fn shell_command(
    command: &str,
    environment: &[(OsString, OsString)],
) -> Option<(PathBuf, Vec<String>)> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::ffi::OsStr;

    let (_, system_root) = environment
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(OsStr::new("SystemRoot")))?;
    let system_root = PathBuf::from(system_root);
    if !system_root.is_absolute() {
        return None;
    }
    let executable = system_root.join("System32/WindowsPowerShell/v1.0/powershell.exe");
    // Redirected PowerShell progress records otherwise pollute command stderr with CLIXML.
    let script = format!(
        "$hullUtf8 = [System.Text.UTF8Encoding]::new($false)\n[Console]::InputEncoding = $hullUtf8\n[Console]::OutputEncoding = $hullUtf8\n$OutputEncoding = $hullUtf8\n$ProgressPreference = 'SilentlyContinue'\n$global:LASTEXITCODE = $null\n{command}\n$hullSucceeded = $?\nif (-not $hullSucceeded) {{\n    if ($null -ne $LASTEXITCODE -and $LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}\n    exit 1\n}}"
    );
    let utf16le = script
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    let arguments = vec![
        "-NoLogo".into(),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-EncodedCommand".into(),
        STANDARD.encode(utf16le),
    ];
    Some((executable, arguments))
}

/// How long a foreground command may hold its seat when nothing is waiting.
const FOREGROUND_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);
/// How long a foreground command may still finish once a message is waiting for its seat.
const MOVE_GRACE: std::time::Duration = std::time::Duration::from_secs(2);
/// What a command still running tells the model, after why it moved.
macro_rules! running_command_note {
    ($opening:literal) => {
        concat!($opening, " Until it exits, do not get its result another way or report provisional figures from it unless asked for live output. Write no progress note before your final reply, and say there once that it is pending. Hull will send the exit code and output once. Do not rerun, poll or read for completion. Its exit wakes you by itself, so end your turn once nothing else needs doing: never start a sleep or other command to wait.")
    };
}
const MOVED_NOTE: &str = running_command_note!(
    "A message is waiting for you, so this command moved to the background and is still running. Handle the message, then end your turn."
);
const LIMIT_NOTE: &str = concat!(
    running_command_note!(
        "This command ran for two minutes, so it moved to the background and is still running. Go on with other work, or end your turn."
    ),
    " If it has already done its work and will not exit, cancel it. A server the user wants up belongs in action start: cancel this one and start it again."
);
pub(crate) const STARTED_NOTE: &str = running_command_note!(
    "This command is still running in the background. Go on with other work, or end your turn."
);

enum ForegroundWait {
    Finished(ToolOutcome),
    /// It runs on in the background and wakes the seat when it exits. Carries what to tell the model.
    Moved(&'static str),
}

/// Whether stopping a seat's turns also stops the commands it left running.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Commands {
    Keep,
    Stop,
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
        .map(|mut activity| {
            // A command that wakes nobody is known only to this process.
            activity
                .running
                .extend(self.inner.shell_tasks.running_from(run));
            activity
        })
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
                let environment = match self.shell_environment(&cancellation).await {
                    Ok(environment) => environment,
                    Err(_) if cancellation.is_cancelled() => return ToolOutcome::Cancelled,
                    Err(error) => return shell_not_started(&error),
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
                let Some((executable, fixed_args)) = shell_command(command, &environment) else {
                    return tool_error(
                        "shell_environment_unavailable",
                        "The Windows system directory is unavailable; PowerShell was not started.",
                    );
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
                    match (action, wake) {
                        (_, true) => shell::CommandMode::Waking,
                        ("start", false) => shell::CommandMode::Background,
                        _ => shell::CommandMode::Foreground,
                    },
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
                    manager.discard(&id);
                    return tool_error(
                        "shell_wake_unavailable",
                        format!("background command was not started: {error}"),
                    );
                }
                let (finished, finished_receiver) = tokio::sync::oneshot::channel();
                let worker_output = handle.output.clone();
                let worker_manager = manager.clone();
                let worker_context = context.clone();
                let worker_id = id.clone();
                let runtime = self.clone();
                let task_cancellation = handle.cancellation.clone();
                let join = tokio::spawn(async move {
                    let outcome = run_bounded_process(
                        ProcessRunConfig {
                            authority,
                            root,
                            executable,
                            fixed_args: fixed_args.into(),
                            stdin_data: None,
                            timeout,
                            environment,
                            max_output_bytes: 64 * 1024,
                        },
                        &worker_context,
                        task_cancellation,
                        Some(worker_output.clone()),
                    )
                    .await
                    .0;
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
                    } else {
                        // A command that outlived its turn no longer has anything to stop.
                        runtime.announce_commands_changed(worker_context.project());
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
                let mut moved_note = wake.then_some(STARTED_NOTE);
                let foreground = action == "run";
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
                    return invalid_tool_arguments();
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
                || hull_store::StoreError::Run(hull_store::RunErrorKind::InvalidTransition);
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
            store.reserve_command(task, source_run, &shell_task)
        })
        .await
    }

    async fn wake_answers_another(
        &self,
        shell_task: &str,
        run: hull_core::RunId,
    ) -> Result<bool, ToolOutcome> {
        let id = shell_task.to_owned();
        self.store_call(move |store| store.command_answers_another(&id, run))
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
        self.store_call(move |store| store.stop_command(&id))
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

    fn announce_commands_changed(&self, project: Option<hull_core::ProjectId>) {
        drop(self.inner.changes.send(crate::RuntimeChange::Data {
            project,
            decision: None,
        }));
    }

    /// The run that started a command of this seat that the user can still stop.
    #[must_use]
    pub fn background_run(
        &self,
        project: Option<hull_core::ProjectId>,
        seat: hull_core::SeatId,
    ) -> Option<hull_core::RunId> {
        self.inner
            .shell_tasks
            .live_run(|scope, owner| scope == project && owner == seat)
    }

    /// Whether quitting now would stop a command, including a server nothing waits for.
    #[must_use]
    pub fn has_running_commands(&self) -> bool {
        self.inner.shell_tasks.live_run(|_, _| true).is_some()
    }

    /// Stops the commands a seat left running, so nothing of its keeps going.
    ///
    /// # Errors
    /// Returns an error if the stop cannot be recorded.
    pub async fn stop_background_commands(
        &self,
        project: Option<hull_core::ProjectId>,
        seat: hull_core::SeatId,
    ) -> Result<(), crate::RuntimeError> {
        let open = self
            .store_call(move |store| store.open_requests(project, Some(seat)))
            .await?;
        let stopped = self
            .inner
            .shell_tasks
            .stop_scope(|scope, owner| scope == project && owner == seat)
            .await;
        let ran = stopped.iter().map(|(_, owner)| *owner).collect();
        for (id, _) in stopped {
            self.store_call(move |store| store.stop_command(&id))
                .await?;
        }
        self.announce_commands_changed(project);
        self.tell_stopped(project, open, ran, Default::default(), Commands::Stop)
            .await;
        Ok(())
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
    /// starts wake dispatch. The wake is due once its source run ends, unless that turn takes the
    /// result into its next step first. A failed save is retried once; what is still unsaved is
    /// tried again at each scheduler scan and by shutdown.
    pub(super) async fn announce_shell_completions(
        &self,
        project: Option<hull_core::ProjectId>,
        owner: hull_core::SeatId,
    ) {
        if !self.deliver_shell_completions(project, owner).await {
            self.deliver_shell_completions(project, owner).await;
        }
    }

    /// Saves results whose earlier save failed, so an idle seat is still woken. The scheduler
    /// calls this on each scan.
    pub(super) async fn save_unsaved_shell_completions(&self) {
        let seats: std::collections::BTreeSet<_> =
            self.inner.shell_tasks.outstanding_seats().collect();
        for (project, owner) in seats {
            self.deliver_shell_completions(project, owner).await;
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
            unsaved |= !self.deliver_shell_completions(project, owner).await;
        }
        if unsaved {
            tracing::error!(
                "finished background command results could not be saved; retry saving results before shutdown"
            );
            return Err(crate::RuntimeError::ShellCompletionPersistenceLost);
        }
        Ok(())
    }

    /// Starts wake dispatch only after a shell completion has been stored. Finalizing unrelated
    /// runs must not claim routine work before the app has supplied its project contexts.
    pub(super) fn start_shell_completion_scheduler(&self) {
        if self.start_routine_scheduler(None).is_ok() {
            self.inner.routine_scheduler_changed.owe_reply();
        }
    }

    /// Returns whether every durable write succeeded.
    /// The worker always persists a completed result; scheduler dispatch is
    /// deliberately separate so busy seats do not lose output on process exit.
    /// Once stored, the normal wake dispatcher owns busy-seat backoff and delivery.
    async fn deliver_shell_completions(
        &self,
        project: Option<hull_core::ProjectId>,
        owner: hull_core::SeatId,
    ) -> bool {
        let mut completions = self.inner.shell_tasks.take_completions_for(owner);
        let mut saved_all = true;
        while let Some(completion) = completions.pop() {
            if self
                .inner
                .shell_tasks
                .quit_save_failed
                .load(Ordering::Acquire)
            {
                self.inner
                    .shell_tasks
                    .finish_delivery(&completion.id, false);
                saved_all = false;
                continue;
            }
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
                                hull_store::RunErrorKind::InvalidTransition,
                            ))?;
                    if record.context.owner != owner || record.context.project() != project {
                        return Err(hull_store::StoreError::Run(
                            hull_store::RunErrorKind::InvalidTransition,
                        ));
                    }
                    store.finish_commands(owner, run, &persisted_task_ids, &context)
                })
                .await;
            match saved {
                Ok(retained) if !retained.is_empty() => {
                    // Owed before the command stops counting, so the work never looks finished.
                    self.start_shell_completion_scheduler();
                    for task_id in &task_ids {
                        self.inner
                            .shell_tasks
                            .finish_delivery(task_id, retained.contains(task_id));
                    }
                    drop(self.inner.changes.send(crate::RuntimeChange::Data {
                        project,
                        decision: None,
                    }));
                }
                Ok(_) => {
                    // The reservation was stopped before this worker reached the store. It did
                    // not create a continuation, so settle the claim without starting dispatch.
                    for task_id in &task_ids {
                        self.inner.shell_tasks.finish_delivery(task_id, false);
                    }
                    self.announce_commands_changed(project);
                }
                Err(error) => {
                    tracing::warn!(%error, ?task_ids, "shell completion wake could not be stored");
                    // A rejected batch says nothing about the other seats' results.
                    if matches!(&error, crate::RuntimeError::Store(failure) if failure.0.is_locked())
                        && self
                            .inner
                            .shutting_down
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .is_some()
                    {
                        self.inner
                            .shell_tasks
                            .quit_save_failed
                            .store(true, Ordering::Release);
                    }
                    for task_id in &task_ids {
                        self.inner.shell_tasks.finish_delivery(task_id, false);
                    }
                    saved_all = false;
                }
            }
        }
        saved_all
    }
}

/// Tells a later turn about a command whose result has yet to arrive.
pub(crate) fn still_running_reminder(command: &str) -> hull_core::Message {
    // Not a system message: providers move those above the whole conversation.
    hull_core::Message::from_text(
        hull_core::Role::User,
        format!(
            "Reminder from Hull, not a message from the user. Your earlier command {command:?} is still running. Hull sends its exit code and output once when it exits, so do not read, poll or rerun it for them. Read it only if asked for live output. If a new message needs only that result, say in one line that it is pending and end your turn; run no command just to wait."
        ),
    )
}

/// Why no command ran when the login shell could not be captured.
pub(crate) fn shell_not_started(error: &super::RuntimeError) -> ToolOutcome {
    tool_error(
        "shell_environment_unavailable",
        format!(
            "No process was started: {error}. A later command tries the login shell again; if it keeps failing, tell the user."
        ),
    )
}

/// What to correct in arguments that pass the schema but not the rules between its fields.
pub(super) fn project_shell_argument_error(arguments: &serde_json::Value) -> Option<String> {
    let action = arguments
        .get("action")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("run");
    let given = |name: &str| arguments.get(name).is_some();
    let text = |name: &str| {
        arguments
            .get(name)
            .and_then(serde_json::Value::as_str)
            .is_some()
    };
    let refused = |names: &[&str], actions: &str| {
        names
            .iter()
            .find(|name| given(name))
            .map(|name| format!("`{name}` applies only to action {actions}; remove it"))
    };
    match action {
        "run" | "start" => {
            if !text("command") {
                Some(format!("`command` is required for action {action}"))
            } else if given("timeout_seconds") && project_shell_timeout_seconds(arguments).is_none()
            {
                Some("`timeout_seconds` must be a positive integer".into())
            } else if action == "run"
                && arguments
                    .get("wake_on_exit")
                    .is_some_and(|value| value != false)
            {
                refused(&["wake_on_exit"], "start")
            } else {
                refused(&["task_id"], "read or cancel")
            }
        }
        "read" | "cancel" if !text("task_id") => {
            Some(format!("`task_id` is required for action {action}"))
        }
        "read" => refused(&["timeout_seconds"], "run or start").or_else(|| {
            if arguments
                .get("after_offset")
                .is_some_and(|value| value.as_u64().is_none())
            {
                Some("`after_offset` must be 0 or more".into())
            } else if arguments.get("max_bytes").is_some_and(|value| {
                !value
                    .as_u64()
                    .is_some_and(|bytes| (1..=shell::MAX_READ_BYTES as u64).contains(&bytes))
            }) {
                Some(format!(
                    "`max_bytes` must be from 1 to {}",
                    shell::MAX_READ_BYTES
                ))
            } else {
                None
            }
        }),
        "cancel" => refused(&["timeout_seconds"], "run or start")
            .or_else(|| refused(&["after_offset", "max_bytes"], "read")),
        _ => Some("`action` must be run, start, read or cancel".into()),
    }
}

#[cfg(unix)]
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

#[cfg(test)]
mod argument_tests {
    use serde_json::json;

    #[cfg(windows)]
    #[test]
    fn native_pipeline_preserves_utf8_text() {
        use std::{ffi::OsString, process::Command};

        let environment = vec![(
            OsString::from("SystemRoot"),
            std::env::var_os("SystemRoot").unwrap(),
        )];
        let (program, arguments) =
            super::shell_command("'café' | git hash-object --stdin", &environment).unwrap();
        let output = Command::new(program).args(arguments).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        // Git hashes the UTF-8 bytes for "café\r\n" as a blob.
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            "c0631715d745523f80b7e7aedb7ec53df9268442"
        );
    }

    #[test]
    fn a_refused_field_is_named_with_the_action_that_takes_it() {
        let error = |arguments| super::project_shell_argument_error(&arguments);
        assert_eq!(
            error(json!({"action":"read","task_id":"t","timeout_seconds":60})).as_deref(),
            Some("`timeout_seconds` applies only to action run or start; remove it")
        );
        assert_eq!(
            error(json!({"command":"true","wake_on_exit":true})).as_deref(),
            Some("`wake_on_exit` applies only to action start; remove it")
        );
        assert_eq!(
            error(json!({"action":"read","task_id":"t","after_offset":0,"max_bytes":65536})),
            None
        );
    }
}
