use hull_core::{ContentBlock, ProjectId, RunContext, ToolOutcome};
use std::{
    ffi::OsString,
    path::PathBuf,
    process::{ExitStatus, Output, Stdio},
    sync::Arc,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command as TokioCommand,
};
use tokio_util::sync::CancellationToken;

use crate::shell;

/// How long open output pipes may hold a command whose shell has exited. A running shell is never
/// limited by this.
const POST_EXIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Clone, Copy)]
pub(super) enum ProcessAuthority {
    Project(ProjectId),
    TargetedProject {
        source: Option<ProjectId>,
        run: hull_core::RunId,
        owner: hull_core::SeatId,
    },
    Host,
}

impl ProcessAuthority {
    fn permits(self, context: &RunContext) -> bool {
        match self {
            Self::Project(project) => context.project() == Some(project),
            Self::TargetedProject { source, run, owner } => {
                context.project() == source && context.run == run && context.owner == owner
            }
            Self::Host => context.project().is_none(),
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
    pub(super) max_output_bytes: usize,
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
    Failed,
}

pub(super) fn spawn_sanitized_process(
    mut command: TokioCommand,
    environment: Vec<(OsString, OsString)>,
    scope: ProcessScope<'_>,
) -> Result<ProcessChild, ProcessSpawnError> {
    match scope {
        ProcessScope::Run { authority, context } if !authority.permits(context) => {
            return Err(ProcessSpawnError::Unauthorized);
        }
        _ => {}
    }
    command.env_clear().envs(environment);
    spawn_process_tree(&mut command).map_err(|_| ProcessSpawnError::Failed)
}

/// A child and the platform object used to clean up any descendants.
pub(super) struct ProcessChild {
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
    #[cfg(unix)]
    group: Option<u32>,
    child: tokio::process::Child,
}

impl std::ops::Deref for ProcessChild {
    type Target = tokio::process::Child;

    fn deref(&self) -> &Self::Target {
        &self.child
    }
}

impl std::ops::DerefMut for ProcessChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}

impl ProcessChild {
    pub(super) fn kill_tree(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            kill_group_best_effort(group, libc::SIGKILL);
        }
        #[cfg(windows)]
        drop(self.job.take());
    }

    pub(super) async fn terminate(&mut self) {
        self.kill_tree();
        #[cfg(unix)]
        if let Err(error) = self.child.start_kill() {
            tracing::warn!(kind = ?error.kind(), "could not kill child process");
        }
        match tokio::time::timeout(POST_EXIT_LIMIT, self.child.wait()).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                tracing::warn!(kind = ?error.kind(), "could not reap child process");
            }
            Err(_) => tracing::warn!("timed out reaping child process"),
        }
    }

    /// Git and gh may leave a hook's own processes running on Unix. Disarm the
    /// drop guard after normal exit, but keep killing the group on cancellation.
    pub(super) async fn wait_for_tool(&mut self) -> std::io::Result<ExitStatus> {
        let status = self.child.wait().await?;
        #[cfg(unix)]
        {
            self.group = None;
        }
        #[cfg(windows)]
        self.kill_tree();
        Ok(status)
    }

    pub(super) async fn wait_with_output(mut self) -> std::io::Result<Output> {
        async fn drain<R: AsyncRead + Unpin>(reader: Option<R>) -> std::io::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            if let Some(mut reader) = reader {
                reader.read_to_end(&mut bytes).await?;
            }
            Ok(bytes)
        }

        drop(self.stdin.take());
        let stdout = self.stdout.take();
        let stderr = self.stderr.take();
        let (status, stdout, stderr) =
            tokio::try_join!(self.wait_for_tool(), drain(stdout), drain(stderr),)?;
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    }
}

impl Drop for ProcessChild {
    fn drop(&mut self) {
        self.kill_tree();
    }
}

#[cfg(unix)]
pub(super) fn spawn_process_tree(command: &mut TokioCommand) -> std::io::Result<ProcessChild> {
    let child = command.kill_on_drop(true).process_group(0).spawn()?;
    let group = child.id();
    Ok(ProcessChild { child, group })
}

#[cfg(windows)]
pub(super) fn spawn_process_tree(command: &mut TokioCommand) -> std::io::Result<ProcessChild> {
    windows::spawn_process_tree(command)
}

#[cfg(windows)]
pub(super) fn windows_path_executable(
    path: &std::ffi::OsStr,
    name: &str,
) -> std::io::Result<PathBuf> {
    std::env::split_paths(path)
        .filter(|entry| entry.is_absolute())
        .map(|entry| entry.join(name))
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "executable not found on PATH")
        })
}

#[cfg(windows)]
mod windows {
    use super::{ProcessChild, TokioCommand};
    use std::{
        io,
        mem::size_of,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
            Threading::{
                CREATE_NO_WINDOW, CREATE_SUSPENDED, GetProcessIdOfThread, OpenThread, ResumeThread,
                THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
            },
        },
    };

    pub(in crate::bounded_process) fn spawn_process_tree(
        command: &mut TokioCommand,
    ) -> io::Result<ProcessChild> {
        let job = kill_on_close_job()?;
        // The initial thread cannot launch a descendant before assignment succeeds.
        let child = command
            .kill_on_drop(true)
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
            .spawn()?;
        let process = child
            .raw_handle()
            .ok_or_else(|| io::Error::other("process handle unavailable"))?;
        // SAFETY: both handles are live, and job assignment accepts a suspended process.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("process ID unavailable"))?;
        let thread = suspended_thread(pid)?;
        // SAFETY: the thread handle belongs to the suspended child in the owned job.
        if unsafe { ResumeThread(thread.as_raw_handle()) } != 1 {
            return Err(io::Error::other(
                "could not resume the initial process thread",
            ));
        }
        Ok(ProcessChild {
            job: Some(job),
            child,
        })
    }

    fn kill_on_close_job() -> io::Result<OwnedHandle> {
        // SAFETY: null arguments create a new unnamed, non-inheritable job.
        let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a non-null result transfers ownership of the job handle to us.
        let job = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: limits is initialized and remains live for the call on the owned job handle.
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    fn suspended_thread(pid: u32) -> io::Result<OwnedHandle> {
        // SAFETY: the OS returns an owned snapshot, or INVALID_HANDLE_VALUE.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a successful snapshot is a closeable handle.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        // SAFETY: the snapshot is live and the thread entry advertises the correct buffer size.
        let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
        while found != 0 {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: the identifier comes from the snapshot; verify ownership after opening.
                let thread = unsafe {
                    OpenThread(
                        THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME,
                        0,
                        entry.th32ThreadID,
                    )
                };
                if thread.is_null() {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: OpenThread returned a valid handle that we now own.
                let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
                // SAFETY: the owned handle permits querying its process identifier.
                if unsafe { GetProcessIdOfThread(thread.as_raw_handle()) } == pid {
                    return Ok(thread);
                }
            }
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            // SAFETY: the same live snapshot and correctly sized thread entry are reused.
            found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
        }
        Err(io::Error::other("initial process thread unavailable"))
    }
}

enum ProcessWait {
    Exited(std::io::Result<ExitStatus>),
    Cancelled,
    TimedOut,
}

pub(super) struct ProcessOutput {
    pub(super) exit_code: Option<i32>,
    pub(super) stdout: String,
    pub(super) stderr: String,
}

/// Runs the process and returns its outcome, plus its exit status and output when it exited.
#[expect(
    clippy::too_many_lines,
    reason = "Process creation, cancellation, timeouts, output capture, and descendant termination share one bounded safety path."
)]
pub(super) async fn run_bounded_process(
    config: ProcessRunConfig,
    context: &RunContext,
    cancellation: CancellationToken,
    task_output: Option<shell::ShellTaskOutput>,
) -> (ToolOutcome, Option<ProcessOutput>) {
    let ProcessRunConfig {
        authority,
        root,
        executable,
        fixed_args,
        stdin_data,
        timeout,
        environment,
        max_output_bytes,
    } = config;
    if cancellation.is_cancelled() {
        return (ToolOutcome::Cancelled, None);
    }
    {
        if cancellation.is_cancelled() || !authority.permits(context) {
            return (
                ToolOutcome::Denied {
                    reason: "process execution is not authorized for this project".into(),
                },
                None,
            );
        }
        let input = stdin_data.unwrap_or_default();
        let deadline = match timeout {
            Some(timeout) => match tokio::time::Instant::now().checked_add(timeout) {
                Some(deadline) => Some(deadline),
                None => {
                    return (
                        ToolOutcome::Error {
                            code: "invalid_process_timeout".into(),
                            message: "process timeout exceeds the supported timer range".into(),
                        },
                        None,
                    );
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
            return (
                ToolOutcome::Error {
                    code: "process_start_failed".into(),
                    message: "authorized process could not be started".into(),
                },
                None,
            );
        };
        let Some(mut stdin) = child.stdin.take() else {
            child.terminate().await;
            return (
                ToolOutcome::Error {
                    code: "process_io_unavailable".into(),
                    message: "process stdin could not be established".into(),
                },
                None,
            );
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let Some(stdout) = stdout else {
            child.terminate().await;
            return (
                ToolOutcome::Error {
                    code: "process_io_unavailable".into(),
                    message: "process stdout could not be established".into(),
                },
                None,
            );
        };
        let Some(stderr) = stderr else {
            child.terminate().await;
            return (
                ToolOutcome::Error {
                    code: "process_io_unavailable".into(),
                    message: "process stderr could not be established".into(),
                },
                None,
            );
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
        // A retained shell that has already exited keeps its result when cancelled; the post-exit
        // wait stays bounded by POST_EXIT_LIMIT.
        let status = match result {
            ProcessWait::Exited(status) => status.ok(),
            ProcessWait::Cancelled => match child.try_wait() {
                Ok(Some(status)) if task_output.is_some() => Some(status),
                _ => {
                    child.terminate().await;
                    stdin_task.abort();
                    reader_cancellation.cancel();
                    drop(tokio::join!(&mut stdout_task, &mut stderr_task));
                    return (ToolOutcome::Cancelled, None);
                }
            },
            ProcessWait::TimedOut => {
                child.terminate().await;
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
                return (
                    ToolOutcome::Error {
                        code: "process_timeout".into(),
                        message: format!(
                            "process timed out; it may have partly run and is not retried{}",
                            partial_output.unwrap_or_default()
                        ),
                    },
                    None,
                );
            }
        };
        if let Some(output) = task_output.as_ref() {
            output.set_exit_code(status.as_ref().and_then(std::process::ExitStatus::code));
        }
        let post_exit = tokio::time::Instant::now() + POST_EXIT_LIMIT;
        let deadline = Some(deadline.map_or(post_exit, |deadline| deadline.min(post_exit)));
        // Anything the command left running in its group ends with it.
        child.kill_tree();
        let drained = {
            let drain = async { tokio::join!(&mut stdin_task, &mut stdout_task, &mut stderr_task) };
            tokio::pin!(drain);
            tokio::select! {
                result = &mut drain => Some(result),
                () = cancellation.cancelled(), if task_output.is_none() => None,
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
            if task_output.is_none() {
                stdin_task.abort();
                stdout_task.abort();
                stderr_task.abort();
            }
            return (
                ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message: if cancellation.is_cancelled() && task_output.is_none() {
                        "process pipe drain was cancelled; outcome unknown; it may have partly run. Inspect state before retrying.".into()
                    } else {
                        "process pipe drain exceeded the deadline; outcome unknown; it may have partly run. Inspect state before retrying.".into()
                    },
                },
                None,
            );
        };
        if stdout_overflow || stderr_overflow {
            let message = format!(
                "process output exceeded the configured limit; captured output is partial (stdout truncated: {stdout_overflow}; stderr truncated: {stderr_overflow})\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr)
            );
            // The status and the captured part stay, so a hook's exit 2 still blocks.
            return (
                ToolOutcome::Error {
                    code: "process_output_limit".into(),
                    message,
                },
                status.map(|status| ProcessOutput {
                    exit_code: status.code(),
                    stdout: String::from_utf8_lossy_owned(stdout),
                    stderr: String::from_utf8_lossy_owned(stderr),
                }),
            );
        }
        let Some(status) = status else {
            return (ToolOutcome::Error {
                code: "outcome_unknown".into(),
                message: "process exit status is unavailable; outcome unknown; it may have partly run. Inspect state before retrying.".into(),
            }, None);
        };
        let output = ProcessOutput {
            exit_code: status.code(),
            stdout: String::from_utf8_lossy_owned(stdout),
            stderr: String::from_utf8_lossy_owned(stderr),
        };
        let outcome = if status.success() {
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: format!("stdout:\n{}\nstderr:\n{}", output.stdout, output.stderr),
                }],
            }
        } else {
            ToolOutcome::Error {
                code: if output.exit_code == Some(2) {
                    "process_exit_2"
                } else {
                    "process_failed"
                }
                .into(),
                message: "authorized process exited unsuccessfully".to_owned(),
            }
        };
        (outcome, Some(output))
    }
}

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
fn kill_group_best_effort(process_group: u32, signal: i32) {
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
    use super::{ProcessRunConfig, run_bounded_process, signalable_process_group};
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
            (super::ProcessAuthority::Host, &context),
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
        let outcome = run_bounded_process(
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
                max_output_bytes: 64 * 1024,
            },
            &context,
            CancellationToken::new(),
            None,
        )
        .await
        .0;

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
