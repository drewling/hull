use super::bounded_process::{ProcessRunConfig, run_bounded_process_with_output};
use super::{
    CancellationToken, ContentBlock, HashMap, PathBuf, RunContext, Runtime, ToolCall, ToolOutcome,
    shell,
};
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
            hull_core::ProjectId,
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
            "run" => {
                let Some(command) = arguments.get("command").and_then(serde_json::Value::as_str)
                else {
                    return ToolOutcome::Error {
                        code: "invalid_shell_action".into(),
                        message: "run requires a command".into(),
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
                let manager = self.inner.shell_tasks.clone();
                let Ok(mut handle) = manager.start(project, context.owner, context.run, output)
                else {
                    return ToolOutcome::Error {
                        code: "shell_task_unavailable".into(),
                        message:
                            "shell task state could not be registered; command was not started"
                                .into(),
                    };
                };
                if manager.mark_running(&handle.id, None).is_err() {
                    return ToolOutcome::Error {
                        code: "shell_task_unavailable".into(),
                        message: "shell task could not start; command was not started".into(),
                    };
                }
                handle.output.capture_preview = true;
                let outcome = run_bounded_process_with_output(
                    ProcessRunConfig {
                        authority,
                        root,
                        executable: PathBuf::from("/bin/sh"),
                        fixed_args: vec!["-c".into(), command.to_owned()].into(),
                        stdin_data: None,
                        timeout: project_shell_timeout_seconds(arguments),
                        environment: environment.values.clone(),
                        max_input_bytes: 0,
                        max_output_bytes: 64 * 1024,
                        capture_error_output: false,
                    },
                    context,
                    cancellation,
                    Some(handle.output.clone()),
                )
                .await;
                let exit_code = handle.output.exit_code();
                let cleanup_complete = handle.output.cleanup_complete();
                let overflow = matches!(&outcome, ToolOutcome::Error { code, .. } if code == "process_output_limit");
                let status = match &outcome {
                    ToolOutcome::Success { .. } => "completed",
                    ToolOutcome::Error { .. } if overflow && exit_code == Some(0) => "completed",
                    ToolOutcome::Error { .. } => "failed",
                    ToolOutcome::Cancelled => "cancelled",
                    ToolOutcome::Denied { .. } => "denied",
                };
                let retain_output = !handle.output.output_failed()
                    && matches!(&outcome, ToolOutcome::Error { code, .. }
                        if overflow || code == "process_timeout" || code == "outcome_unknown" || exit_code.is_some());
                let finish_manager = manager.clone();
                let finish_id = handle.id.clone();
                if tokio::task::spawn_blocking(move || {
                    finish_manager.finish(
                        &finish_id,
                        shell::ShellTaskCompletion {
                            status,
                            exit_code,
                            detail: None,
                            cleanup_complete,
                        },
                        retain_output,
                    )
                })
                .await
                .is_err()
                {
                    return ToolOutcome::Error {
                        code: "outcome_unknown".into(),
                        message: "shell completed but output state could not be finalized; do not retry without inspection".into(),
                    };
                }
                if handle.output.output_failed() && !matches!(&outcome, ToolOutcome::Cancelled) {
                    return ToolOutcome::Error {
                        code: "shell_output_unavailable".into(),
                        message: "shell output storage failed; output is incomplete and the command outcome may be unknown; do not retry without inspection".into(),
                    };
                }
                if overflow && exit_code == Some(0) {
                    let id = handle.id;
                    let owner = context.owner;
                    let run = context.run;
                    return shell_task_outcome(
                        tokio::task::spawn_blocking(move || {
                            manager.read(&id, project, owner, run, 0, shell::MAX_READ_BYTES)
                        })
                        .await
                        .unwrap_or(Err(shell::ShellTaskAccessError::Unavailable)),
                    );
                }
                match outcome {
                    ToolOutcome::Error { code, message } if retain_output => ToolOutcome::Error {
                        code,
                        message: format!(
                            "{message}\nOutput can be read with shell action read, task_id {}, after_offset 0, during this run.",
                            handle.id
                        ),
                    },
                    other => other,
                }
            }
            "start" => {
                let Some(command) = arguments.get("command").and_then(serde_json::Value::as_str)
                else {
                    return ToolOutcome::Error {
                        code: "invalid_shell_action".into(),
                        message: "start requires a command".into(),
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
                let environment = environment.values.clone();
                let timeout = project_shell_timeout_seconds(arguments);
                if cancellation.is_cancelled() {
                    return ToolOutcome::Cancelled;
                }
                let Ok(Ok(output)) = tokio::task::spawn_blocking(tempfile::tempfile).await else {
                    return ToolOutcome::Error {
                        code: "shell_task_unavailable".into(),
                        message: "background task output storage could not be created; command was not started".into(),
                    };
                };
                if cancellation.is_cancelled() {
                    return ToolOutcome::Cancelled;
                }
                let manager = self.inner.shell_tasks.clone();
                let Ok(handle) = manager.start(project, context.owner, context.run, output) else {
                    return ToolOutcome::Error {
                        code: "shell_task_unavailable".into(),
                        message:
                            "background task state could not be registered; command was not started"
                                .into(),
                    };
                };
                let id = handle.id.clone();
                let output = handle.output.clone();
                let worker_output = output.clone();
                let worker_manager = manager.clone();
                let worker_context = context.clone();
                let worker_id = id.clone();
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
                    let cleanup_complete = worker_output.cleanup_complete();
                    let completion = match outcome {
                        ToolOutcome::Success { .. } => shell::ShellTaskCompletion {
                            status: "completed",
                            exit_code: worker_output.exit_code(),
                            detail: None,
                            cleanup_complete,
                        },
                        ToolOutcome::Error { code, message } => shell::ShellTaskCompletion {
                            status: "failed",
                            exit_code: worker_output.exit_code(),
                            detail: Some(format!("{code}: {message}")),
                            cleanup_complete,
                        },
                        ToolOutcome::Cancelled => shell::ShellTaskCompletion {
                            status: "cancelled",
                            exit_code: worker_output.exit_code(),
                            detail: None,
                            cleanup_complete,
                        },
                        ToolOutcome::Denied { reason } => shell::ShellTaskCompletion {
                            status: "denied",
                            exit_code: worker_output.exit_code(),
                            detail: Some(reason),
                            cleanup_complete,
                        },
                    };
                    if tokio::task::spawn_blocking(move || {
                        worker_manager.finish(&worker_id, completion, true)
                    })
                    .await
                    .is_err()
                    {
                        tracing::warn!("background task completion could not be recorded");
                    }
                });
                if manager.attach(&id, join).await.is_err() {
                    handle.cancellation.cancel();
                    return ToolOutcome::Error {
                        code: "outcome_unknown".into(),
                        message:
                            "background task was admitted but its worker could not be attached; outcome unknown; it may have partly run. Inspect state before retrying."
                                .into(),
                    };
                }
                let owner = context.owner;
                let run = context.run;
                shell_task_outcome(
                    tokio::task::spawn_blocking(move || {
                        manager.read(&id, project, owner, run, 0, shell::MAX_READ_BYTES)
                    })
                    .await
                    .unwrap_or(Err(shell::ShellTaskAccessError::Unavailable)),
                )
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
        Err(shell::ShellTaskAccessError::Missing) => ToolOutcome::Error {
            code: "outcome_unknown".into(),
                message: "background task handle is unavailable; execution state is uncertain and it was not restarted".into(),
        },
        Err(shell::ShellTaskAccessError::Denied) => ToolOutcome::Denied {
            reason: "background task belongs to a different project or seat generation".into(),
        },
        Err(shell::ShellTaskAccessError::OutputUnavailable) => ToolOutcome::Error {
            code: "shell_output_unavailable".into(),
            message: "background output storage failed; output is incomplete and the command outcome may be unknown; do not retry without inspection".into(),
        },
        Err(shell::ShellTaskAccessError::Unavailable) => ToolOutcome::Error {
            code: "outcome_unknown".into(),
                message: "background task state could not be read".into(),
        },
    }
}
