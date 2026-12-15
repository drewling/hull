use super::bounded_process::{ProcessRunConfig, run_bounded_process_with_output};
use super::{
    CancellationToken, ContentBlock, HashMap, PathBuf, RunContext, Runtime, ToolCall, ToolOutcome,
    shell,
};
use crate::tools::tool_error;
use std::ffi::OsString;

impl Runtime {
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
                let Some(environment) = self.inner.shell_environment.as_ref() else {
                    return ToolOutcome::Error {
                        code: "shell_environment_unavailable".into(),
                        message: "Login shell environment is unavailable; command was not started."
                            .into(),
                    };
                };
                let mut environment = environment.values.clone();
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
                let manager = self.inner.shell_tasks.clone();
                let Ok(handle) = manager.start(
                    project,
                    context.owner,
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
                let output = handle.output.clone();
                if action == "run" {
                    match manager.mark_running(&id, None) {
                        Ok(()) => {}
                        Err(shell::ShellTaskAdmissionError::Cancelled) => return ToolOutcome::Cancelled,
                        Err(shell::ShellTaskAdmissionError::Unavailable) => return ToolOutcome::Error {
                            code: "shell_task_unavailable".into(),
                            message: "shell task could not enter the running state; command was not started".into(),
                        },
                    }
                    let task_cancellation = handle.cancellation.clone();
                    let process = run_bounded_process_with_output(
                        ProcessRunConfig {
                            authority,
                            root,
                            executable: PathBuf::from("/bin/sh"),
                            fixed_args: vec!["-c".into(), command.to_owned()].into(),
                            stdin_data: None,
                            timeout,
                            environment,
                            max_input_bytes: 0,
                            max_output_bytes: 64 * 1024,
                            capture_error_output: false,
                        },
                        context,
                        task_cancellation.clone(),
                        Some(output.clone()),
                    );
                    tokio::pin!(process);
                    let outcome = tokio::select! {
                        biased;
                        () = cancellation.cancelled() => {
                            task_cancellation.cancel();
                            process.await
                        }
                        outcome = &mut process => outcome,
                    };
                    let completion = shell_task_completion(&outcome, &output);
                    let finish_manager = manager.clone();
                    let finish_id = id.clone();
                    if tokio::task::spawn_blocking(move || {
                        finish_manager.finish(&finish_id, completion)
                    })
                    .await
                    .is_err()
                    {
                        return tool_error(
                            "shell_task_unavailable",
                            "shell finished; output unavailable",
                        );
                    }
                    if cancellation.is_cancelled() && matches!(outcome, ToolOutcome::Cancelled) {
                        return ToolOutcome::Cancelled;
                    }
                    let owner = context.owner;
                    let run = context.run;
                    let result = tokio::task::spawn_blocking(move || {
                        manager.read(&id, project, owner, run, 0, shell::MAX_READ_BYTES)
                    })
                    .await
                    .unwrap_or(Err(shell::ShellTaskAccessError::Unavailable));
                    let page = shell_task_outcome(result);
                    return match (outcome, page) {
                        (ToolOutcome::Success { .. }, page) => page,
                        (
                            ToolOutcome::Error { code, message },
                            ToolOutcome::Success { content },
                        ) => {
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
                    };
                }
                let worker_output = output.clone();
                let worker_manager = manager.clone();
                let worker_context = context.clone();
                let worker_id = id.clone();
                let runtime = self.clone();
                let command = command.to_owned();
                let task_cancellation = handle.cancellation.clone();
                let join = tokio::spawn(async move {
                    let outcome = match worker_manager.acquire_active_slot(&task_cancellation).await
                    {
                        Ok(active_permit) => match worker_manager
                            .mark_running(&worker_id, Some(active_permit))
                        {
                            Ok(()) => {
                                run_bounded_process_with_output(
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
                                        capture_error_output: false,
                                    },
                                    &worker_context,
                                    task_cancellation,
                                    Some(worker_output.clone()),
                                )
                                .await
                            }
                            Err(shell::ShellTaskAdmissionError::Cancelled) => {
                                ToolOutcome::Cancelled
                            }
                            Err(shell::ShellTaskAdmissionError::Unavailable) => {
                                ToolOutcome::Error {
                                    code: "shell_task_unavailable".into(),
                                    message: "background task could not enter the running state"
                                        .into(),
                                }
                            }
                        },
                        Err(shell::ShellTaskAdmissionError::Cancelled) => ToolOutcome::Cancelled,
                        Err(shell::ShellTaskAdmissionError::Unavailable) => ToolOutcome::Error {
                            code: "shell_task_unavailable".into(),
                            message: "background task capacity is unavailable".into(),
                        },
                    };
                    let completion = shell_task_completion(&outcome, &worker_output);
                    let finish_manager = worker_manager.clone();
                    let finish_id = worker_id.clone();
                    let Ok(ended) = tokio::task::spawn_blocking(move || {
                        finish_manager.finish(&finish_id, completion)
                    })
                    .await
                    else {
                        tracing::warn!("background task completion could not be recorded");
                        return;
                    };
                    // Stopping the command wakes nobody.
                    if let Some((status, _)) = ended
                        && wake
                        && status != "cancelled"
                    {
                        runtime
                            .announce_shell_completions(
                                worker_context.project(),
                                worker_context.owner,
                                None,
                            )
                            .await;
                    }
                });
                if manager.attach(&id, join).await.is_err() {
                    handle.cancellation.cancel();
                    return tool_error("shell_task_unavailable", "worker attach failed");
                }
                let owner = context.owner;
                let run = context.run;
                let read_manager = manager.clone();
                let read_id = id.clone();
                let result = tokio::task::spawn_blocking(move || {
                    read_manager.read(&read_id, project, owner, run, 0, shell::MAX_READ_BYTES)
                })
                .await
                .unwrap_or(Err(shell::ShellTaskAccessError::Unavailable));
                if result.is_err() {
                    handle.cancellation.cancel();
                    if let Err(error) = manager.cancel(&id, project, owner, run).await
                        && error != shell::ShellTaskAccessError::OutputUnavailable
                    {
                        tracing::warn!(?error, "background task cleanup could not be confirmed");
                    }
                    return shell_task_outcome(result);
                }
                shell_task_outcome(result)
            }
            "read" | "cancel" => {
                let Some(id) = arguments.get("task_id").and_then(serde_json::Value::as_str) else {
                    return ToolOutcome::Error {
                        code: "invalid_shell_action".into(),
                        message: "read and cancel require a task_id".into(),
                    };
                };
                let result = if action == "cancel" {
                    self.inner
                        .shell_tasks
                        .cancel(id, project, context.owner, context.run)
                        .await
                } else {
                    let manager = self.inner.shell_tasks.clone();
                    let id = id.to_owned();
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
                    tokio::task::spawn_blocking(move || {
                        manager.read(&id, project, owner, run, after, max_bytes)
                    })
                    .await
                    .unwrap_or(Err(shell::ShellTaskAccessError::Unavailable))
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

    /// Tells a seat about its finished waking commands in one message. A seat that is busy
    /// hears when its run ends, so a burst of exits is one turn, not one per command.
    pub(super) async fn announce_shell_completions(
        &self,
        project: Option<hull_core::ProjectId>,
        owner: hull_core::SeatId,
        ending_run: Option<hull_core::RunId>,
    ) {
        let busy = self.inner.active.lock().is_ok_and(|runs| {
            runs.iter()
                .any(|(run, active)| active.owner == owner && Some(*run) != ending_run)
        });
        if busy {
            return;
        }
        let completions = self.inner.shell_tasks.take_completions(owner);
        if completions.is_empty() {
            return;
        }
        let mut text = String::new();
        for completion in &completions {
            let exit = completion
                .exit_code
                .map_or_else(|| "none".to_owned(), |code| code.to_string());
            let output = match completion.output_bytes {
                0 => "no output".to_owned(),
                bytes => format!("{bytes} bytes of output"),
            };
            text.push_str(&format!(
                "Background shell command {} finished: status {}, exit code {exit}, {output}. Command: {}\n",
                completion.id, completion.status, completion.command
            ));
        }
        text.push_str("Read output with the shell action read and the task_id. Do not rerun them.");
        let display = match completions.as_slice() {
            [one] => format!("Shell command finished ({})", one.status),
            many => format!("{} shell commands finished", many.len()),
        };
        if let Err(error) = self
            .queue_seat_message(
                (project, owner),
                owner,
                (text, Some(display)),
                None,
                None,
                None,
                crate::tools::messaging::Settle::No,
            )
            .await
        {
            tracing::warn!(?error, "shell command wake could not be delivered");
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
        cleanup_complete: output.cleanup_complete(),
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
                    "cleanup_complete": view.cleanup_complete,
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
        Err(shell::ShellTaskAccessError::Missing | shell::ShellTaskAccessError::Unavailable) => {
            ToolOutcome::Error {
                code: "shell_task_unavailable".into(),
                message: "shell task state could not be read".into(),
            }
        }
    }
}
