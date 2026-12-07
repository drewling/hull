#[cfg(unix)]
use hull_core::ContentBlock;
use hull_core::{ProjectId, RunContext, ToolOutcome};
use std::{ffi::OsString, path::PathBuf, sync::Arc};
#[cfg(unix)]
use std::process::Stdio;
#[cfg(unix)]
use tokio::io::AsyncWriteExt;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command as TokioCommand,
};
use tokio_util::sync::CancellationToken;

use crate::shell;

#[derive(Clone, Copy)]
pub(super) enum ProcessAuthority {
    Project(ProjectId),
    TargetedProject {
        source: Option<ProjectId>,
        run: hull_core::RunId,
        owner: hull_core::SeatId,
    },
    HostHook,
}

impl ProcessAuthority {
    fn permits(self, context: &RunContext) -> bool {
        match self {
            Self::Project(project) => context.project() == Some(project),
            Self::TargetedProject { source, run, owner } => {
                context.project() == source && context.run == run && context.owner == owner
            }
            Self::HostHook => context.project().is_none(),
        }
    }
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

#[derive(Clone, Copy)]
pub(super) enum ProcessScope<'a> {
    Run {
        authority: ProcessAuthority,
        context: &'a RunContext,
    },
    #[cfg(unix)]
    StartupEnvironment,
}

pub(super) enum ProcessSpawnError {
    Unauthorized,
    #[cfg(unix)]
    Failed,
    #[cfg(not(unix))]
    UnsupportedPlatform,
}

#[cfg(unix)]
pub(super) fn spawn_sanitized_process(
    mut command: TokioCommand,
    environment: Vec<(OsString, OsString)>,
    scope: ProcessScope<'_>,
) -> Result<tokio::process::Child, ProcessSpawnError> {
    use std::os::unix::process::CommandExt;
    if let ProcessScope::Run { authority, context } = scope
        && !authority.permits(context)
    {
        return Err(ProcessSpawnError::Unauthorized);
    }
    command.env_clear().envs(environment).kill_on_drop(true);
    command.as_std_mut().process_group(0);
    command.spawn().map_err(|_| ProcessSpawnError::Failed)
}

#[cfg(unix)]
enum ProcessWait {
    Exited(std::io::Result<std::process::ExitStatus>),
    Cancelled,
    TimedOut,
}

#[cfg(unix)]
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
        if cancellation.is_cancelled() || !authority.permits(context) {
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
                code: "process_io_unavailable".into(),
                message: "process stdin could not be established".into(),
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
                code: "process_io_unavailable".into(),
                message: "process stdout could not be established".into(),
            };
        };
        let Some(stderr) = stderr else {
            kill_group_best_effort(process_group, libc::SIGKILL);
            if let Err(error) = child.wait().await {
                tracing::warn!(kind = ?error.kind(), "could not reap process after stderr setup failed");
            }
            return ToolOutcome::Error {
                code: "process_io_unavailable".into(),
                message: "process stderr could not be established".into(),
            };
        };
        let mut stdin_task = tokio::spawn(async move {
            stdin.write_all(input.as_bytes()).await?;
            stdin.shutdown().await
        });
        let stdout_limit = max_output_bytes.div_ceil(2);
        let stderr_limit = max_output_bytes / 2;
        let reader_cancellation = CancellationToken::new();
        let mut stdout_task = tokio::spawn(read_limited(
            stdout,
            stdout_limit,
            task_output.clone().map(|output| (output, "stdout")),
            reader_cancellation.clone(),
        ));
        let mut stderr_task = tokio::spawn(read_limited(
            stderr,
            stderr_limit,
            task_output.clone().map(|output| (output, "stderr")),
            reader_cancellation.clone(),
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
                reader_cancellation.cancel();
                drop(tokio::join!(&mut stdout_task, &mut stderr_task));
                return ToolOutcome::Cancelled;
            }
            ProcessWait::TimedOut => {
                let cleanup_complete = terminate_process_group(&mut child, process_group).await;
                if let Some(output) = task_output.as_ref() {
                    output.set_cleanup_complete(cleanup_complete);
                }
                stdin_task.abort();
                let drained = if task_output.is_some() {
                    reader_cancellation.cancel();
                    Ok(tokio::join!(&mut stdout_task, &mut stderr_task))
                } else {
                    tokio::time::timeout(std::time::Duration::from_secs(1), async {
                        tokio::join!(&mut stdout_task, &mut stderr_task)
                    })
                    .await
                };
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
            if !signalable_process_group(process_group) {
                if let Some(output) = task_output.as_ref() {
                    output.set_cleanup_complete(false);
                }
                stdin_task.abort();
                reader_cancellation.cancel();
                drop(tokio::join!(&mut stdout_task, &mut stderr_task));
                return ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message: "process group could not be safely verified; outcome unknown; it may have partly run. Inspect state before retrying.".into(),
                };
            }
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
                    reader_cancellation.cancel();
                    drop(tokio::join!(&mut stdout_task, &mut stderr_task));
                    return ToolOutcome::Cancelled;
                }
                if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
                    let cleanup_complete = terminate_process_group(&mut child, process_group).await;
                    if let Some(output) = task_output.as_ref() {
                        output.set_cleanup_complete(cleanup_complete);
                    }
                    stdin_task.abort();
                    reader_cancellation.cancel();
                    drop(tokio::join!(&mut stdout_task, &mut stderr_task));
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
                () = cancellation.cancelled() => {
                    if task_output.is_some() {
                        reader_cancellation.cancel();
                        drop(drain.await);
                    }
                    None
                },
                () = wait_for_deadline(deadline) => {
                    if task_output.is_some() {
                        reader_cancellation.cancel();
                        drop(drain.await);
                    }
                    None
                },
            }
        };
        let Some((_, Ok(Ok((stdout, stdout_overflow))), Ok(Ok((stderr, stderr_overflow))))) =
            drained
        else {
            let cleanup_complete = terminate_process_group(&mut child, process_group).await;
            if let Some(output) = task_output.as_ref() {
                output.set_cleanup_complete(cleanup_complete);
            }
            if task_output.is_none() {
                stdin_task.abort();
                stdout_task.abort();
                stderr_task.abort();
            }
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

pub(super) async fn read_limited<R>(
    mut reader: R,
    limit: usize,
    task_output: Option<(shell::ShellTaskOutput, &'static str)>,
    cancellation: CancellationToken,
) -> std::io::Result<(Vec<u8>, bool)>
where
    R: AsyncRead + Unpin,
{
    let mut output = Vec::new();
    let mut overflow = false;
    let streaming_output = task_output.is_some();
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let count = tokio::select! {
            () = cancellation.cancelled() => break,
            result = reader.read(&mut buffer) => match result {
                Ok(count) => count,
                Err(error) => {
                    if let Some((sink, _)) = task_output.as_ref() {
                        sink.fail_output();
                    }
                    return Err(error);
                }
            },
        };
        if count == 0 {
            break;
        }
        if let Some((sink, stream)) = task_output.as_ref() {
            let write_sink = sink.clone();
            let stream = *stream;
            let chunk = buffer[..count].to_vec();
            let failed = tokio::task::spawn_blocking(move || {
                write_sink.append(stream, &chunk);
                write_sink.output_failed()
            })
            .await;
            if !matches!(failed, Ok(false)) {
                sink.fail_output();
                return Err(std::io::Error::other("shell output storage failed"));
            }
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
pub(super) async fn terminate_process_group(
    child: &mut tokio::process::Child,
    process_group: u32,
) -> bool {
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
fn signalable_process_group(process_group: u32) -> bool {
    let Ok(group) = i32::try_from(process_group) else {
        return false;
    };
    // SAFETY: getpgrp and getpgid only query process-group membership.
    if group <= 1 || group == unsafe { libc::getpgrp() } {
        return false;
    }
    let actual = unsafe { libc::getpgid(group) };
    actual == group
        || (actual == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH))
}

#[cfg(unix)]
pub(super) fn kill_group_best_effort(process_group: u32, signal: i32) {
    if !signalable_process_group(process_group) {
        tracing::warn!(process_group, "refusing to signal an unsafe process group");
        return;
    }
    let Ok(group) = i32::try_from(process_group) else {
        return;
    };
    // SAFETY: validated group is neither the application's group nor a nonpositive PID.
    if unsafe { libc::kill(-group, signal) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            tracing::warn!(process_group, signal, kind = ?error.kind(), "could not signal process group");
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{ProcessRunConfig, run_bounded_process_with_output, signalable_process_group};
    use hull_core::{ProjectId, RunContext, RunId, SeatId, TaskId, ToolOutcome};
    use std::{ffi::OsString, path::PathBuf, time::Duration};
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn process_group_signals_reject_invalid_own_and_nonleader_groups() {
        // SAFETY: getpgrp reads the calling process's group without signalling it.
        let own_group = u32::try_from(unsafe { libc::getpgrp() }).unwrap();
        assert!(!signalable_process_group(0));
        assert!(!signalable_process_group(1));
        assert!(!signalable_process_group(own_group));
        assert!(!signalable_process_group(u32::MAX));
        let mut child = tokio::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let child_id = child.id().unwrap();
        assert!(
            !signalable_process_group(child_id),
            "a child in our group is not its own group leader"
        );
        child.kill().await.unwrap();
        child.wait().await.unwrap();

        use std::os::unix::process::CommandExt;
        let mut command = tokio::process::Command::new("/bin/sleep");
        command.arg("30").as_std_mut().process_group(0);
        let mut leader = command.spawn().unwrap();
        assert!(signalable_process_group(leader.id().unwrap()));
        leader.kill().await.unwrap();
        leader.wait().await.unwrap();
    }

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
pub(super) fn process_group_exists(process_group: u32) -> bool {
    let Ok(group) = i32::try_from(process_group) else {
        return false;
    };
    // SAFETY: getpgrp only reads the application's process group.
    if group <= 1 || group == unsafe { libc::getpgrp() } {
        return false;
    }
    // SAFETY: signal zero probes the validated group without delivering a signal.
    if unsafe { libc::kill(-group, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
pub(super) fn spawn_sanitized_process(
    _command: TokioCommand,
    _environment: Vec<(OsString, OsString)>,
    scope: ProcessScope<'_>,
) -> Result<tokio::process::Child, ProcessSpawnError> {
    match scope {
        ProcessScope::Run { authority, context } if !authority.permits(context) => {
            Err(ProcessSpawnError::Unauthorized)
        }
        _ => Err(ProcessSpawnError::UnsupportedPlatform),
    }
}

#[cfg(not(unix))]
pub(super) async fn run_bounded_process_with_output(
    config: ProcessRunConfig,
    context: &RunContext,
    cancellation: CancellationToken,
    _task_output: Option<shell::ShellTaskOutput>,
) -> ToolOutcome {
    if config
        .stdin_data
        .as_ref()
        .is_some_and(|input| input.len() > config.max_input_bytes)
    {
        return ToolOutcome::Error {
            code: "process_input_limit".into(),
            message: "process input exceeds the configured limit".into(),
        };
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    if !config.authority.permits(context) {
        return ToolOutcome::Denied {
            reason: "process execution is not authorized for this project".into(),
        };
    }
    ToolOutcome::Error {
        code: "unsupported_platform".into(),
        message: "shell and hook process execution are unavailable on this platform".into(),
    }
}

#[cfg(all(test, not(unix)))]
mod unsupported_platform_tests {
    use super::*;
    use hull_core::{RunId, RunTarget, SeatId, TaskId};

    #[tokio::test]
    async fn unsupported_processes_preserve_scope_and_cancellation_without_starting() {
        let project = ProjectId::new();
        let context = RunContext {
            run: RunId::new(),
            owner: SeatId::new(),
            target: RunTarget::Project {
                project,
                task: TaskId::new(),
            },
        };
        let root = tempfile::tempdir().unwrap();
        let config = |authority| ProcessRunConfig {
            authority,
            root: root.path().to_owned(),
            executable: PathBuf::from("HULL_WINDOWS_PROCESS_MUST_NOT_RUN"),
            fixed_args: Vec::new().into(),
            stdin_data: None,
            timeout: None,
            environment: Vec::new(),
            max_input_bytes: 0,
            max_output_bytes: 0,
            capture_error_output: false,
        };
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(matches!(
            run_bounded_process_with_output(
                config(ProcessAuthority::Project(project)),
                &context,
                cancelled,
                None,
            )
            .await,
            ToolOutcome::Cancelled
        ));
        assert!(matches!(
            run_bounded_process_with_output(
                config(ProcessAuthority::Project(ProjectId::new())),
                &context,
                CancellationToken::new(),
                None,
            )
            .await,
            ToolOutcome::Denied { .. }
        ));
        assert!(matches!(
            run_bounded_process_with_output(
                config(ProcessAuthority::Project(project)),
                &context,
                CancellationToken::new(),
                None,
            )
            .await,
            ToolOutcome::Error { code, .. } if code == "unsupported_platform"
        ));
        for (authority, unauthorized) in [
            (ProcessAuthority::Project(project), false),
            (ProcessAuthority::Project(ProjectId::new()), true),
            (ProcessAuthority::HostHook, true),
        ] {
            let result = spawn_sanitized_process(
                TokioCommand::new("HULL_WINDOWS_PROCESS_MUST_NOT_RUN"),
                Vec::new(),
                ProcessScope::Run { authority, context: &context },
            );
            assert!(matches!(
                (result, unauthorized),
                (Err(ProcessSpawnError::Unauthorized), true)
                    | (Err(ProcessSpawnError::UnsupportedPlatform), false)
            ));
        }
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
