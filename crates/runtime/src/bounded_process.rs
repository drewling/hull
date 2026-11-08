use hull_core::{ContentBlock, ProjectId, RunContext, ToolOutcome};
use std::{ffi::OsString, path::PathBuf, process::Stdio, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command as TokioCommand,
};
use tokio_util::sync::CancellationToken;

use crate::shell;

pub(super) struct ProcessRunConfig {
    pub(super) project: ProjectId,
    pub(super) root: PathBuf,
    pub(super) executable: PathBuf,
    pub(super) fixed_args: Arc<[String]>,
    pub(super) stdin_data: Option<String>,
    pub(super) timeout: Option<std::time::Duration>,
    pub(super) environment: Vec<(OsString, OsString)>,
    pub(super) max_input_bytes: usize,
    pub(super) max_output_bytes: usize,
    pub(super) capture_error_output: bool,
}

enum ProcessWait {
    Exited(std::io::Result<std::process::ExitStatus>),
    Cancelled,
    TimedOut,
}

#[allow(
    clippy::too_many_lines,
    reason = "Spawn, cancellation, timeout and descendant cleanup form one process-safety state machine."
)]
pub(super) async fn run_bounded_process(
    config: ProcessRunConfig,
    context: &RunContext,
    cancellation: CancellationToken,
) -> ToolOutcome {
    run_bounded_process_with_output(config, context, cancellation, None).await
}

#[allow(
    clippy::too_many_lines,
    reason = "The streaming variant shares the process-safety state machine and adds bounded output drainage."
)]
pub(super) async fn run_bounded_process_with_output(
    config: ProcessRunConfig,
    context: &RunContext,
    cancellation: CancellationToken,
    task_output: Option<shell::ShellTaskOutput>,
) -> ToolOutcome {
    let ProcessRunConfig {
        project,
        root,
        executable,
        fixed_args,
        stdin_data,
        timeout,
        environment,
        max_input_bytes,
        max_output_bytes,
        capture_error_output,
    } = config;
    if stdin_data
        .as_ref()
        .is_some_and(|input| input.len() > max_input_bytes)
    {
        return ToolOutcome::Error {
            code: "process_input_limit".into(),
            message: "process input exceeds the configured limit".into(),
        };
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "process was admitted but did not start".into(),
        };
    }
    #[cfg(not(unix))]
    {
        let _ = (
            project,
            root,
            executable,
            fixed_args,
            timeout,
            max_output_bytes,
            stdin_data,
            environment,
        );
        ToolOutcome::Error {
            code: "process_platform_unsupported".into(),
            message: "bounded process execution is unavailable on this platform".into(),
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        if cancellation.is_cancelled() || project != context.scope.project() {
            return ToolOutcome::Denied {
                reason: "process execution is not authorized for this project".into(),
            };
        }
        let input = stdin_data.unwrap_or_default();
        let deadline = match timeout {
            Some(timeout) => match tokio::time::Instant::now().checked_add(timeout) {
                Some(deadline) => Some(deadline),
                None => {
                    return ToolOutcome::Error {
                        code: "invalid_process_timeout".into(),
                        message: "process timeout exceeds the supported timer range".into(),
                    };
                }
            },
            None => None,
        };
        let mut command = TokioCommand::new(executable);
        command
            .args(fixed_args.iter())
            .current_dir(root)
            .env_clear()
            .envs(environment)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let Ok(mut child) = command.spawn() else {
            return ToolOutcome::Error {
                code: "process_start_failed".into(),
                message: "authorized process could not be started".into(),
            };
        };
        let Some(process_group) = child.id() else {
            return ToolOutcome::Unknown {
                reason: "process started without a recoverable process identity".into(),
            };
        };
        let Some(mut stdin) = child.stdin.take() else {
            let _ = signal_process_group(process_group, libc::SIGKILL);
            let _ = child.wait().await;
            return ToolOutcome::Unknown {
                reason: "process stdin could not be established".into(),
            };
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let Some(stdout) = stdout else {
            let _ = signal_process_group(process_group, libc::SIGKILL);
            let _ = child.wait().await;
            return ToolOutcome::Unknown {
                reason: "process stdout could not be established".into(),
            };
        };
        let Some(stderr) = stderr else {
            let _ = signal_process_group(process_group, libc::SIGKILL);
            let _ = child.wait().await;
            return ToolOutcome::Unknown {
                reason: "process stderr could not be established".into(),
            };
        };
        let mut stdin_task = tokio::spawn(async move {
            stdin.write_all(input.as_bytes()).await?;
            stdin.shutdown().await
        });
        let stdout_limit = max_output_bytes.div_ceil(2);
        let stderr_limit = max_output_bytes / 2;
        let mut stdout_task = tokio::spawn(read_limited(
            stdout,
            stdout_limit,
            task_output.clone().map(|output| (output, "stdout")),
        ));
        let mut stderr_task = tokio::spawn(read_limited(
            stderr,
            stderr_limit,
            task_output.clone().map(|output| (output, "stderr")),
        ));
        let result = tokio::select! {
            status = child.wait() => ProcessWait::Exited(status),
            () = cancellation.cancelled() => ProcessWait::Cancelled,
            () = wait_for_deadline(deadline) => ProcessWait::TimedOut,
        };
        let status = match result {
            ProcessWait::Exited(status) => status.ok(),
            ProcessWait::Cancelled => {
                let cleanup_complete = terminate_process_group(&mut child, process_group).await;
                if let Some(output) = task_output.as_ref() {
                    output.set_cleanup_complete(cleanup_complete);
                }
                stdin_task.abort();
                stdout_task.abort();
                stderr_task.abort();
                return ToolOutcome::Unknown {
                    reason: "process was cancelled and its effect is not replayable".into(),
                };
            }
            ProcessWait::TimedOut => {
                let cleanup_complete = terminate_process_group(&mut child, process_group).await;
                if let Some(output) = task_output.as_ref() {
                    output.set_cleanup_complete(cleanup_complete);
                }
                stdin_task.abort();
                let drained = tokio::time::timeout(std::time::Duration::from_secs(1), async {
                    tokio::join!(&mut stdout_task, &mut stderr_task)
                })
                .await;
                let partial_output = match drained {
                    Ok((
                        Ok(Ok((stdout, stdout_truncated))),
                        Ok(Ok((stderr, stderr_truncated))),
                    )) if task_output.is_none() => Some(format!(
                        "\nPartial output before timeout (stdout truncated: {stdout_truncated}; stderr truncated: {stderr_truncated}):\nstdout:\n{}\nstderr:\n{}",
                        String::from_utf8_lossy(&stdout),
                        String::from_utf8_lossy(&stderr)
                    )),
                    Ok(_) => None,
                    Err(_) => {
                        stdout_task.abort();
                        stderr_task.abort();
                        None
                    }
                };
                return ToolOutcome::Unknown {
                    reason: format!(
                        "process timed out and its effect is not replayable{}",
                        partial_output.unwrap_or_default()
                    ),
                };
            }
        };
        if let Some(output) = task_output.as_ref() {
            output.set_exit_code(status.as_ref().and_then(std::process::ExitStatus::code));
        }
        if process_group_exists(process_group) {
            let _ = signal_process_group(process_group, libc::SIGTERM);
            loop {
                if !process_group_exists(process_group) {
                    break;
                }
                if cancellation.is_cancelled() {
                    let cleanup_complete = terminate_process_group(&mut child, process_group).await;
                    if let Some(output) = task_output.as_ref() {
                        output.set_cleanup_complete(cleanup_complete);
                    }
                    stdin_task.abort();
                    stdout_task.abort();
                    stderr_task.abort();
                    return ToolOutcome::Unknown {
                        reason: "process was cancelled while descendants were stopping; reconciliation is required".into(),
                    };
                }
                if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
                    let cleanup_complete = terminate_process_group(&mut child, process_group).await;
                    if let Some(output) = task_output.as_ref() {
                        output.set_cleanup_complete(cleanup_complete);
                    }
                    stdin_task.abort();
                    stdout_task.abort();
                    stderr_task.abort();
                    return ToolOutcome::Unknown {
                        reason: "process descendants did not quiesce before the deadline; reconciliation is required".into(),
                    };
                }
                tokio::select! {
                    () = cancellation.cancelled() => {}
                    () = wait_for_deadline(deadline) => {}
                    () = tokio::time::sleep(std::time::Duration::from_millis(20)) => {}
                }
            }
        }
        if let Some(output) = task_output.as_ref() {
            output.set_cleanup_complete(!process_group_exists(process_group));
        }
        let drained = {
            let drain = async { tokio::join!(&mut stdin_task, &mut stdout_task, &mut stderr_task) };
            tokio::pin!(drain);
            tokio::select! {
                result = &mut drain => Some(result),
                () = cancellation.cancelled() => None,
                () = wait_for_deadline(deadline) => None,
            }
        };
        let Some((_, Ok(Ok((stdout, stdout_overflow))), Ok(Ok((stderr, stderr_overflow))))) =
            drained
        else {
            let cleanup_complete = terminate_process_group(&mut child, process_group).await;
            if let Some(output) = task_output.as_ref() {
                output.set_cleanup_complete(cleanup_complete);
            }
            stdin_task.abort();
            stdout_task.abort();
            stderr_task.abort();
            return ToolOutcome::Unknown {
                reason: if cancellation.is_cancelled() {
                    "process pipe drain was cancelled; reconciliation is required".into()
                } else {
                    "process pipe drain exceeded the deadline; reconciliation is required".into()
                },
            };
        };
        if stdout_overflow || stderr_overflow {
            return ToolOutcome::Error {
                code: "process_output_limit".into(),
                message: format!(
                    "process output exceeded the configured limit; captured output is partial (stdout truncated: {stdout_overflow}; stderr truncated: {stderr_overflow})\nstdout:\n{}\nstderr:\n{}",
                    String::from_utf8_lossy(&stdout),
                    String::from_utf8_lossy(&stderr)
                ),
            };
        }
        match status {
            Some(status) if status.success() => ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: format!(
                        "stdout:\n{}\nstderr:\n{}",
                        String::from_utf8_lossy(&stdout),
                        String::from_utf8_lossy(&stderr)
                    ),
                }],
            },
            Some(status) => {
                let exit_code = status.code();
                let message = if capture_error_output {
                    format!(
                        "exit_status: {exit_code:?}\nstdout:\n{}\nstderr:\n{}",
                        String::from_utf8_lossy(&stdout),
                        String::from_utf8_lossy(&stderr)
                    )
                } else {
                    "authorized process exited unsuccessfully".to_owned()
                };
                ToolOutcome::Error {
                    code: if exit_code == Some(2) {
                        "process_exit_2"
                    } else {
                        "process_failed"
                    }
                    .into(),
                    message,
                }
            }
            None => ToolOutcome::Unknown {
                reason: "process exit status is unavailable; reconciliation is required".into(),
            },
        }
    }
}

#[cfg(unix)]
async fn wait_for_deadline(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

async fn read_limited<R>(
    mut reader: R,
    limit: usize,
    task_output: Option<(shell::ShellTaskOutput, &'static str)>,
) -> std::io::Result<(Vec<u8>, bool)>
where
    R: AsyncRead + Unpin,
{
    let mut output = Vec::new();
    let mut overflow = false;
    let streaming_output = task_output.is_some();
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        if let Some((sink, stream)) = task_output.as_ref() {
            sink.append(stream, &buffer[..count]);
        }
        if !streaming_output {
            let remaining = limit.saturating_sub(output.len());
            let keep = remaining.min(count);
            output.extend_from_slice(&buffer[..keep]);
            overflow |= keep != count;
        }
    }
    Ok((output, overflow))
}

#[cfg(unix)]
async fn terminate_process_group(child: &mut tokio::process::Child, process_group: u32) -> bool {
    let _ = signal_process_group(process_group, libc::SIGKILL);
    let _ = child.start_kill();
    let child_reaped = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
        .await
        .is_ok();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while process_group_exists(process_group) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    child_reaped && !process_group_exists(process_group)
}

#[cfg(unix)]
fn signal_process_group(process_group: u32, signal: i32) -> bool {
    // SAFETY: negative pid addresses only the process group created for this child.
    unsafe { libc::kill(-process_group.cast_signed(), signal) == 0 }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{ProcessRunConfig, run_bounded_process};
    use hull_core::{ProjectId, RunContext, RunId, Scope, SeatId, TaskId, ToolOutcome};
    use std::{ffi::OsString, path::PathBuf, time::Duration};
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn timeout_result_keeps_captured_stdout_and_stderr() {
        let project = ProjectId::new();
        let root = tempfile::tempdir().unwrap();
        let context = RunContext::new(
            RunId::new(),
            TaskId::new(),
            Scope::new(project, None, None).unwrap(),
            SeatId::new(),
            Vec::new(),
        );
        let outcome = run_bounded_process(
            ProcessRunConfig {
                project,
                root: root.path().to_path_buf(),
                executable: PathBuf::from("/bin/sh"),
                fixed_args: vec![
                    "-c".to_owned(),
                    "printf 'before-timeout'; printf 'stderr-before-timeout' >&2; sleep 30"
                        .to_owned(),
                ]
                .into(),
                stdin_data: None,
                timeout: Some(Duration::from_millis(100)),
                environment: vec![(OsString::from("PATH"), OsString::from("/bin:/usr/bin"))],
                max_input_bytes: 0,
                max_output_bytes: 64 * 1024,
                capture_error_output: false,
            },
            &context,
            CancellationToken::new(),
        )
        .await;

        let ToolOutcome::Unknown { reason } = outcome else {
            panic!("timed-out process should have an uncertain result");
        };
        assert!(reason.contains("process timed out"));
        assert!(reason.contains("before-timeout"));
        assert!(reason.contains("stderr-before-timeout"));
        assert!(reason.contains("stdout truncated: false"));
        assert!(reason.contains("stderr truncated: false"));
    }
}

#[cfg(unix)]
fn process_group_exists(process_group: u32) -> bool {
    // SAFETY: signal zero probes existence without delivering a signal.
    if unsafe { libc::kill(-process_group.cast_signed(), 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}
