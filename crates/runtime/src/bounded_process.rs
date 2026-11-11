use hull_core::{ContentBlock, ProjectId, RunContext, ToolOutcome};
use std::{ffi::OsString, path::PathBuf, process::Stdio, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command as TokioCommand,
};
use tokio_util::sync::CancellationToken;

use crate::shell;

#[derive(Clone, Copy)]
pub(super) enum ProcessAuthority {
    Project(ProjectId),
    HostHook,
}

pub(super) struct ProcessRunConfig {
    pub(super) authority: ProcessAuthority,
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

enum ProcessScope<'a> {
    Run {
        authority: ProcessAuthority,
        context: &'a RunContext,
    },
    StartupEnvironment,
}

enum ProcessSpawnError {
    Unauthorized,
    Failed,
}

fn spawn_sanitized_process(
    mut command: TokioCommand,
    environment: Vec<(OsString, OsString)>,
    scope: ProcessScope<'_>,
) -> Result<tokio::process::Child, ProcessSpawnError> {
    use std::os::unix::process::CommandExt;
    if let ProcessScope::Run { authority, context } = scope {
        let authorized = match authority {
            ProcessAuthority::Project(project) => context.project() == Some(project),
            ProcessAuthority::HostHook => context.project().is_none(),
        };
        if !authorized {
            return Err(ProcessSpawnError::Unauthorized);
        }
    }
    command.env_clear().envs(environment).kill_on_drop(true);
    command.as_std_mut().process_group(0);
    command.spawn().map_err(|_| ProcessSpawnError::Failed)
}

struct StartupProcessGuard {
    process_group: u32,
    reader: tokio::task::AbortHandle,
    armed: bool,
}

impl Drop for StartupProcessGuard {
    fn drop(&mut self) {
        if self.armed {
            kill_group_best_effort(self.process_group, libc::SIGKILL);
            self.reader.abort();
        }
    }
}

/// Runs only the startup login-shell probe and never exposes its raw output in errors or logs.
pub(super) async fn capture_login_output(
    shell: PathBuf,
    script: String,
    environment: Vec<(OsString, OsString)>,
    cancellation: CancellationToken,
) -> Result<Vec<u8>, crate::RuntimeError> {
    const OUTPUT_LIMIT: usize = 1024 * 1024;
    if cancellation.is_cancelled() {
        return Err(crate::RuntimeError::LoginShellEnvironment("cancelled"));
    }
    let mut command = TokioCommand::new(shell);
    command
        .args(["-l", "-c", &script])
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = spawn_sanitized_process(command, environment, ProcessScope::StartupEnvironment)
        .map_err(|_| crate::RuntimeError::LoginShellEnvironment("could not start"))?;
    let group = child
        .id()
        .ok_or(crate::RuntimeError::LoginShellEnvironment(
            "process identity unavailable",
        ))?;
    let stdout = child
        .stdout
        .take()
        .ok_or(crate::RuntimeError::LoginShellEnvironment(
            "output unavailable",
        ))?;
    let mut reader = tokio::spawn(read_limited(stdout, OUTPUT_LIMIT, None));
    let mut guard = StartupProcessGuard {
        process_group: group,
        reader: reader.abort_handle(),
        armed: true,
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = tokio::select! {
        status = child.wait() => status.map_err(|_| crate::RuntimeError::LoginShellEnvironment("could not wait"))?,
        () = cancellation.cancelled() => {
            terminate_process_group(&mut child, group).await;
            return Err(crate::RuntimeError::LoginShellEnvironment("cancelled"));
        }
        () = tokio::time::sleep_until(deadline) => {
            terminate_process_group(&mut child, group).await;
            return Err(crate::RuntimeError::LoginShellEnvironment("timed out after 10 seconds"));
        }
    };
    if process_group_exists(group) {
        kill_group_best_effort(group, libc::SIGKILL);
    }
    let output = tokio::select! {
        output = &mut reader => output.map_err(|_| crate::RuntimeError::LoginShellEnvironment("output unavailable"))?
            .map_err(|_| crate::RuntimeError::LoginShellEnvironment("output unavailable"))?,
        () = cancellation.cancelled() => return Err(crate::RuntimeError::LoginShellEnvironment("cancelled")),
        () = tokio::time::sleep_until(deadline) => return Err(crate::RuntimeError::LoginShellEnvironment("timed out after 10 seconds")),
    };
    guard.armed = false;
    if !status.success() {
        return Err(crate::RuntimeError::LoginShellEnvironment(
            "shell exited unsuccessfully",
        ));
    }
    if output.1 {
        return Err(crate::RuntimeError::LoginShellEnvironment(
            "output exceeded 1 MiB",
        ));
    }
    Ok(output.0)
}

enum ProcessWait {
    Exited(std::io::Result<std::process::ExitStatus>),
    Cancelled,
    TimedOut,
}

#[expect(
    clippy::too_many_lines,
    reason = "Process creation, cancellation, timeouts, output capture, and descendant cleanup share one bounded safety path."
)]
pub(super) async fn run_bounded_process_with_output(
    config: ProcessRunConfig,
    context: &RunContext,
    cancellation: CancellationToken,
    task_output: Option<shell::ShellTaskOutput>,
) -> ToolOutcome {
    let ProcessRunConfig {
        authority,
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
        return ToolOutcome::Cancelled;
    }
    {
        let authorized = match authority {
            ProcessAuthority::Project(project) => context.project() == Some(project),
            ProcessAuthority::HostHook => context.project().is_none(),
        };
        if cancellation.is_cancelled() || !authorized {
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
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let Ok(mut child) = spawn_sanitized_process(
            command,
            environment,
            ProcessScope::Run { authority, context },
        ) else {
            return ToolOutcome::Error {
                code: "process_start_failed".into(),
                message: "authorized process could not be started".into(),
            };
        };
        let Some(process_group) = child.id() else {
            return ToolOutcome::Error {
                code: "outcome_unknown".into(),
                message: "process started without a recoverable process identity; outcome unknown; it may have partly run. Inspect state before retrying.".into(),
            };
        };
        let Some(mut stdin) = child.stdin.take() else {
            kill_group_best_effort(process_group, libc::SIGKILL);
            if let Err(error) = child.wait().await {
                tracing::warn!(kind = ?error.kind(), "could not reap process after stdin setup failed");
            }
            return ToolOutcome::Error {
                code: "outcome_unknown".into(),
                message: "process stdin could not be established; outcome unknown; it may have partly run. Inspect state before retrying.".into(),
            };
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let Some(stdout) = stdout else {
            kill_group_best_effort(process_group, libc::SIGKILL);
            if let Err(error) = child.wait().await {
                tracing::warn!(kind = ?error.kind(), "could not reap process after stdout setup failed");
            }
            return ToolOutcome::Error {
                code: "outcome_unknown".into(),
                message: "process stdout could not be established; outcome unknown; it may have partly run. Inspect state before retrying.".into(),
            };
        };
        let Some(stderr) = stderr else {
            kill_group_best_effort(process_group, libc::SIGKILL);
            if let Err(error) = child.wait().await {
                tracing::warn!(kind = ?error.kind(), "could not reap process after stderr setup failed");
            }
            return ToolOutcome::Error {
                code: "outcome_unknown".into(),
                message: "process stderr could not be established; outcome unknown; it may have partly run. Inspect state before retrying.".into(),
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
                return ToolOutcome::Cancelled;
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
                return ToolOutcome::Error {
                    code: "process_timeout".into(),
                    message: format!(
                        "process timed out; it may have partly run and is not retried{}",
                        partial_output.unwrap_or_default()
                    ),
                };
            }
        };
        if let Some(output) = task_output.as_ref() {
            output.set_exit_code(status.as_ref().and_then(std::process::ExitStatus::code));
        }
        if process_group_exists(process_group) {
            kill_group_best_effort(process_group, libc::SIGTERM);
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
                    return ToolOutcome::Cancelled;
                }
                if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
                    let cleanup_complete = terminate_process_group(&mut child, process_group).await;
                    if let Some(output) = task_output.as_ref() {
                        output.set_cleanup_complete(cleanup_complete);
                    }
                    stdin_task.abort();
                    stdout_task.abort();
                    stderr_task.abort();
                    return ToolOutcome::Error {
                        code: "outcome_unknown".into(),
                            message: "process descendants did not quiesce before the deadline; outcome unknown; it may have partly run. Inspect state before retrying.".into(),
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
            return ToolOutcome::Error {
                code: "outcome_unknown".into(),
                message: if cancellation.is_cancelled() {
                    "process pipe drain was cancelled; outcome unknown; it may have partly run. Inspect state before retrying.".into()
                } else {
                    "process pipe drain exceeded the deadline; outcome unknown; it may have partly run. Inspect state before retrying.".into()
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
            None => ToolOutcome::Error {
                code: "outcome_unknown".into(),
                message: "process exit status is unavailable; outcome unknown; it may have partly run. Inspect state before retrying.".into(),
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
    kill_group_best_effort(process_group, libc::SIGKILL);
    if let Err(error) = child.start_kill() {
        tracing::warn!(kind = ?error.kind(), "could not kill child process");
    }
    let child_reaped =
        match tokio::time::timeout(std::time::Duration::from_secs(5), child.wait()).await {
            Ok(Ok(_)) => true,
            Ok(Err(error)) => {
                tracing::warn!(kind = ?error.kind(), "could not reap child process");
                false
            }
            Err(_) => {
                tracing::warn!("timed out reaping child process");
                false
            }
        };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while process_group_exists(process_group) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    child_reaped && !process_group_exists(process_group)
}

#[cfg(unix)]
fn kill_group_best_effort(process_group: u32, signal: i32) {
    // SAFETY: negative pid addresses only the process group created for this child.
    if unsafe { libc::kill(-process_group.cast_signed(), signal) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            tracing::warn!(process_group, signal, kind = ?error.kind(), "could not signal process group");
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{ProcessRunConfig, run_bounded_process_with_output};
    use hull_core::{ProjectId, RunContext, RunId, SeatId, TaskId, ToolOutcome};
    use std::{ffi::OsString, path::PathBuf, time::Duration};
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn process_authority_never_crosses_host_or_project_scope() {
        let project = ProjectId::new();
        let context = RunContext {
            run: RunId::new(),
            owner: SeatId::new(),
            target: hull_core::RunTarget::Project {
                project,
                task: TaskId::new(),
            },
        };
        let host = RunContext {
            target: hull_core::RunTarget::Host,
            ..context.clone()
        };
        for (authority, actual) in [
            (super::ProcessAuthority::Project(ProjectId::new()), &context),
            (super::ProcessAuthority::Project(project), &host),
            (super::ProcessAuthority::HostHook, &context),
        ] {
            let result = super::spawn_sanitized_process(
                tokio::process::Command::new("/bin/true"),
                Vec::new(),
                super::ProcessScope::Run {
                    authority,
                    context: actual,
                },
            );
            assert!(matches!(
                result,
                Err(super::ProcessSpawnError::Unauthorized)
            ));
        }
    }

    #[tokio::test]
    async fn timeout_result_keeps_captured_stdout_and_stderr() {
        let project = ProjectId::new();
        let root = tempfile::tempdir().unwrap();
        let context = RunContext {
            run: RunId::new(),
            owner: SeatId::new(),
            target: hull_core::RunTarget::Project {
                project,
                task: TaskId::new(),
            },
        };
        let outcome = run_bounded_process_with_output(
            ProcessRunConfig {
                authority: super::ProcessAuthority::Project(project),
                root: root.path().to_path_buf(),
                executable: PathBuf::from("/bin/sh"),
                fixed_args: vec![
                    "-c".to_owned(),
                    "printf 'before-timeout'; printf 'stderr-before-timeout' >&2; sleep 30"
                        .to_owned(),
                ]
                .into(),
                stdin_data: None,
                timeout: Some(Duration::from_secs(2)),
                environment: vec![(OsString::from("PATH"), OsString::from("/bin:/usr/bin"))],
                max_input_bytes: 0,
                max_output_bytes: 64 * 1024,
                capture_error_output: false,
            },
            &context,
            CancellationToken::new(),
            None,
        )
        .await;

        let ToolOutcome::Error {
            code,
            message: reason,
        } = outcome
        else {
            panic!("timed-out process should be an error");
        };
        assert_eq!(code, "process_timeout");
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
