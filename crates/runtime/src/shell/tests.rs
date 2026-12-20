use super::*;
use hull_core::{RunId, SeatId};

fn owner() -> SeatId {
    SeatId::new()
}

fn start_task(
    tasks: &ShellTasks,
    project: Option<ProjectId>,
    owner: SeatId,
    run: RunId,
) -> ShellTaskHandle {
    let handle = tasks
        .start(
            project,
            (project, owner),
            (run, hull_core::ToolCallId::new()),
            tempfile::tempfile().unwrap(),
            "test command",
            false,
            Vec::new(),
        )
        .expect("register background task");
    let permit = tasks
        .active_slots
        .clone()
        .try_acquire_owned()
        .expect("test task is within active capacity");
    tasks
        .mark_running(&handle.id, Some(permit))
        .expect("start background task");
    handle
}

#[test]
fn source_read_settles_a_completion_already_claimed_for_persistence() {
    let tasks = ShellTasks::default();
    let project = Some(ProjectId::new());
    let owner = owner();
    let run = RunId::new();
    let handle = tasks
        .start(
            project,
            (project, owner),
            (run, hull_core::ToolCallId::new()),
            tempfile::tempfile().unwrap(),
            "test command",
            true,
            Vec::new(),
        )
        .unwrap();
    tasks.finish(
        &handle.id,
        ShellTaskCompletion {
            status: "completed",
            exit_code: Some(0),
            detail: None,
            cleanup_complete: Some(true),
        },
    );
    let claim = tasks.take_completions_for(owner, None);
    assert_eq!(claim.len(), 1);
    tasks.result_read(&handle.id, run);
    // A store write that was already in flight may still finish, but it cannot leave another
    // in-memory delivery claim after the source has consumed the result.
    tasks.finish_delivery(&handle.id, true);
    assert!(tasks.take_completions_for(owner, None).is_empty());
}

/// A waking command that records a completion only once it is told to stop.
async fn start_racing_wake(tasks: &Arc<ShellTasks>, owner: SeatId, run: RunId) -> String {
    let handle = tasks
        .start(
            None,
            (None, owner),
            (run, ToolCallId::new()),
            tempfile::tempfile().unwrap(),
            "test command",
            true,
            Vec::new(),
        )
        .unwrap();
    let worker = {
        let tasks = tasks.clone();
        let id = handle.id.clone();
        let cancellation = handle.cancellation.clone();
        tokio::spawn(async move {
            cancellation.cancelled().await;
            tasks.finish(
                &id,
                ShellTaskCompletion {
                    status: "completed",
                    exit_code: Some(0),
                    detail: None,
                    cleanup_complete: Some(true),
                },
            );
        })
    };
    tasks.attach(&handle.id, worker).await.unwrap();
    handle.id
}

#[tokio::test]
async fn a_completion_that_wins_the_race_wakes_after_shutdown_but_not_after_explicit_cancel() {
    let tasks = Arc::new(ShellTasks::default());
    let (stopped_owner, shutdown_owner) = (owner(), owner());
    let (stopped_run, shutdown_run) = (RunId::new(), RunId::new());
    let stopped = start_racing_wake(&tasks, stopped_owner, stopped_run).await;
    start_racing_wake(&tasks, shutdown_owner, shutdown_run).await;

    let view = tasks
        .cancel(&stopped, None, stopped_owner, stopped_run)
        .await
        .unwrap();
    tasks.shutdown().await;

    assert_eq!(view.status, "completed");
    assert!(tasks.take_completions_for(stopped_owner, None).is_empty());
    assert_eq!(tasks.take_completions_for(shutdown_owner, None).len(), 1);
}

#[tokio::test]
async fn background_task_admission_waits_for_capacity_and_keeps_completed_reads() {
    let tasks = ShellTasks::default();
    let project = Some(ProjectId::new());
    let owner = owner();
    let run = RunId::new();
    let handles = (0..MAX_ACTIVE_TASKS)
        .map(|_| start_task(&tasks, project, owner, run))
        .collect::<Vec<_>>();
    assert_eq!(tasks.active_slots.available_permits(), 0);
    let queued = tasks
        .start(
            project,
            (project, owner),
            (run, hull_core::ToolCallId::new()),
            tempfile::tempfile().unwrap(),
            "test command",
            false,
            Vec::new(),
        )
        .expect("register task beyond active capacity");
    assert_eq!(
        tasks
            .read(&queued.id, project, owner, run, 0, MAX_READ_BYTES)
            .unwrap()
            .status,
        "queued"
    );
    let cancellation = queued.cancellation.clone();
    let mut waiting = Box::pin(tasks.acquire_active_slot(&cancellation));
    tokio::select! {
        result = &mut waiting => panic!("capacity was unexpectedly available: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    let completed = &handles[0];
    tasks.finish(
        &completed.id,
        ShellTaskCompletion {
            status: "completed",
            exit_code: Some(0),
            detail: None,
            cleanup_complete: Some(true),
        },
    );
    let permit = waiting.await.expect("completion releases active capacity");
    tasks
        .mark_running(&queued.id, Some(permit))
        .expect("queued task starts after completion");
    assert_eq!(tasks.active_slots.available_permits(), 0);
    tasks.finish(
        &queued.id,
        ShellTaskCompletion {
            status: "completed",
            exit_code: Some(0),
            detail: None,
            cleanup_complete: Some(true),
        },
    );
    assert_eq!(
        tasks
            .read(&completed.id, project, owner, run, 0, MAX_READ_BYTES)
            .unwrap()
            .status,
        "completed"
    );
}

#[tokio::test]
async fn cancelled_queued_task_keeps_its_completion_record() {
    let tasks = ShellTasks::default();
    let project = Some(ProjectId::new());
    let owner = owner();
    let run = RunId::new();
    let _handles = (0..MAX_ACTIVE_TASKS)
        .map(|_| start_task(&tasks, project, owner, run))
        .collect::<Vec<_>>();
    let queued = tasks
        .start(
            project,
            (project, owner),
            (run, hull_core::ToolCallId::new()),
            tempfile::tempfile().unwrap(),
            "test command",
            false,
            Vec::new(),
        )
        .expect("register task beyond active capacity");
    let mut waiting = Box::pin(tasks.acquire_active_slot(&queued.cancellation));
    tokio::select! {
        result = &mut waiting => panic!("capacity was unexpectedly available: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    queued.cancellation.cancel();
    assert!(matches!(
        waiting.await,
        Err(ShellTaskAdmissionError::Cancelled)
    ));
    tasks.finish(
        &queued.id,
        ShellTaskCompletion {
            status: "cancelled",
            exit_code: None,
            detail: None,
            cleanup_complete: Some(true),
        },
    );
    assert_eq!(
        tasks
            .read(&queued.id, project, owner, run, 0, MAX_READ_BYTES)
            .unwrap()
            .status,
        "cancelled"
    );
}

#[test]
fn task_reads_are_bounded_and_handles_are_fenced_to_their_run() {
    let tasks = ShellTasks::default();
    let project = Some(ProjectId::new());
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);
    handle
        .output
        .append("stdout", &vec![b'x'; MAX_READ_BYTES + 100]);
    tasks.finish(
        &handle.id,
        ShellTaskCompletion {
            status: "completed",
            exit_code: Some(0),
            detail: None,
            cleanup_complete: Some(true),
        },
    );

    let view = tasks
        .read(&handle.id, project, owner, run, 0, usize::MAX)
        .unwrap();
    assert!(!view.gap);
    assert_eq!(view.output.len(), MAX_READ_BYTES);

    assert!(matches!(
        tasks.read(&handle.id, project, owner, RunId::new(), 0, MAX_READ_BYTES),
        Err(ShellTaskAccessError::Denied)
    ));
}

#[test]
fn task_handles_are_scoped_to_their_project_seat_and_run() {
    let tasks = ShellTasks::default();
    let project = Some(ProjectId::new());
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);

    assert!(matches!(
        tasks.read(
            &handle.id,
            Some(ProjectId::new()),
            owner,
            run,
            0,
            MAX_READ_BYTES
        ),
        Err(ShellTaskAccessError::Denied)
    ));
    assert!(matches!(
        tasks.read(&handle.id, project, SeatId::new(), run, 0, MAX_READ_BYTES),
        Err(ShellTaskAccessError::Denied)
    ));
}

#[test]
fn paged_output_retains_utf8_before_the_old_ring_limit() {
    let tasks = ShellTasks::default();
    let project = Some(ProjectId::new());
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);
    handle.output.append("stdout", "🦀".as_bytes());
    handle.output.append("stdout", &vec![b'x'; MAX_READ_BYTES]);

    let view = tasks
        .read(&handle.id, project, owner, run, 0, MAX_READ_BYTES)
        .unwrap();
    assert!(!view.gap);
    assert!(view.output.starts_with("🦀"));
    assert!(!view.output.contains('\u{FFFD}'));
    assert!(view.next_offset < handle.output.task.state.lock().unwrap().next_offset);
}

#[test]
fn stdout_stays_contiguous_across_reads_and_stderr_is_labelled_on_switches() {
    let tasks = ShellTasks::default();
    let project = Some(ProjectId::new());
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);
    for piece in [
        r#"{"url":"https://exa"#,
        "mple.com/a?b=1&",
        r#"c=2","n":1}"#,
    ] {
        handle.output.append("stdout", piece.as_bytes());
    }
    handle.output.append("stderr", b"warn");
    handle.output.append("stdout", b"\nlater");
    let view = tasks
        .read(&handle.id, project, owner, run, 0, MAX_READ_BYTES)
        .unwrap();
    let (json, rest) = view.output.split_once("\n[stderr] ").unwrap();
    let value: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(value["url"], "https://example.com/a?b=1&c=2");
    assert_eq!(rest, "warn\n[stdout] \nlater");
}

#[test]
fn secret_output_is_redacted_across_streaming_chunks() {
    let tasks = ShellTasks::default();
    let project = Some(ProjectId::new());
    let owner = owner();
    let run = RunId::new();
    let handle = tasks
        .start(
            project,
            (project, owner),
            (run, hull_core::ToolCallId::new()),
            tempfile::tempfile().unwrap(),
            "printf token-value",
            false,
            vec!["token".into(), "token-value".into()],
        )
        .unwrap();
    tasks.mark_running(&handle.id, None).unwrap();
    handle.output.append("stdout", b"token-");
    handle.output.append("stdout", b"value");
    tasks.finish(
        &handle.id,
        ShellTaskCompletion {
            status: "completed",
            exit_code: Some(0),
            detail: None,
            cleanup_complete: Some(true),
        },
    );
    let output = tasks
        .read(&handle.id, project, owner, run, 0, MAX_READ_BYTES)
        .unwrap()
        .output;
    assert_eq!(output, "[redacted]");
    assert!(!output.contains("token-value"));
    assert_eq!(
        tasks
            .read(&handle.id, project, owner, run, 0, MAX_READ_BYTES)
            .unwrap()
            .command,
        "printf [redacted]"
    );
}

fn retained_shell(
    root: &std::path::Path,
    project: ProjectId,
    run: RunId,
    script: &str,
) -> (
    crate::bounded_process::ProcessRunConfig,
    hull_core::RunContext,
) {
    use crate::bounded_process::{ProcessAuthority, ProcessRunConfig};
    let context = hull_core::RunContext {
        run,
        owner: owner(),
        target: hull_core::RunTarget::Project {
            project,
            task: hull_core::TaskId::new(),
        },
    };
    let config = ProcessRunConfig {
        authority: ProcessAuthority::Project(project),
        root: root.to_path_buf(),
        executable: "/bin/sh".into(),
        fixed_args: vec!["-c".into(), script.into()].into(),
        stdin_data: None,
        timeout: None,
        environment: Vec::new(),
        max_input_bytes: 0,
        max_output_bytes: MAX_READ_BYTES,
    };
    (config, context)
}

#[tokio::test]
async fn cancel_during_the_post_exit_wait_keeps_an_exited_shells_completion() {
    use crate::bounded_process::run_bounded_process;
    let root = tempfile::tempdir().unwrap();
    let tasks = ShellTasks::default();
    let (project, owner, run) = (ProjectId::new(), owner(), RunId::new());
    let handle = start_task(&tasks, Some(project), owner, run);
    // The shell exits at once while a descendant in its group ignores SIGTERM for a moment.
    let (config, context) = retained_shell(
        root.path(),
        project,
        run,
        "(trap '' TERM; sleep 0.3) & echo done",
    );
    let cancel_later = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        handle.cancellation.cancel();
    };
    let ((outcome, output), ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(
            run_bounded_process(
                config,
                &context,
                handle.cancellation.clone(),
                Some(handle.output.clone()),
            ),
            cancel_later
        )
    })
    .await
    .unwrap();
    assert!(matches!(outcome, hull_core::ToolOutcome::Success { .. }));
    assert_eq!(output.expect("completed shell output").exit_code, Some(0));
    let retained = tasks
        .read(&handle.id, Some(project), owner, run, 0, MAX_READ_BYTES)
        .unwrap();
    assert!(retained.output.contains("done"));
}

#[tokio::test]
async fn failed_spool_terminates_a_no_timeout_process_ignoring_broken_pipe() {
    use crate::bounded_process::run_bounded_process;
    let root = tempfile::tempdir().unwrap();
    let tasks = ShellTasks::default();
    let (project, run) = (ProjectId::new(), RunId::new());
    let handle = start_task(&tasks, Some(project), owner(), run);
    handle.output.task.state.lock().unwrap().output = std::fs::File::open("/dev/null").unwrap();
    let (config, context) = retained_shell(
        root.path(),
        project,
        run,
        "trap '' PIPE; printf x || :; exec /bin/sleep 100000",
    );
    let cancellation = handle.cancellation.clone();
    let output = handle.output.clone();
    let worker_cancellation = cancellation.clone();
    let mut worker = tokio::spawn(async move {
        run_bounded_process(config, &context, worker_cancellation, Some(output))
            .await
            .0
    });
    let completed = tokio::time::timeout(std::time::Duration::from_secs(3), &mut worker).await;
    if completed.is_err() {
        cancellation.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(10), worker)
            .await
            .unwrap()
            .unwrap();
        panic!("failed spool left the no-timeout process running");
    }
    assert!(matches!(
        completed.unwrap().unwrap(),
        hull_core::ToolOutcome::Cancelled
    ));
    assert!(handle.output.output_failed());
    assert_eq!(handle.output.cleanup_complete(), Some(true));
}

#[tokio::test]
async fn background_reader_error_marks_output_failed_and_cancels_task() {
    struct FailedReader;
    impl tokio::io::AsyncRead for FailedReader {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Err(std::io::Error::other("injected read error")))
        }
    }
    let tasks = ShellTasks::default();
    let handle = start_task(&tasks, Some(ProjectId::new()), owner(), RunId::new());
    let result = crate::bounded_process::read_limited(
        FailedReader,
        MAX_READ_BYTES,
        Some((handle.output.clone(), "stdout")),
        CancellationToken::new(),
    )
    .await;
    assert!(result.is_err());
    assert!(handle.output.output_failed());
    assert!(handle.cancellation.is_cancelled());
}

#[test]
fn failed_output_write_is_reported_instead_of_a_complete_page() {
    let tasks = ShellTasks::default();
    let project = Some(ProjectId::new());
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);
    let readonly = std::fs::File::open("/dev/null").unwrap();
    handle.output.task.state.lock().unwrap().output = readonly;
    handle.output.append("stdout", b"lost");
    assert!(handle.output.output_failed());
    assert!(matches!(
        tasks.read(&handle.id, project, owner, run, 0, MAX_READ_BYTES),
        Err(ShellTaskAccessError::OutputUnavailable)
    ));
}

struct ObservedRead {
    inner: tokio::io::DuplexStream,
    observed: Option<tokio::sync::oneshot::Sender<()>>,
}
impl tokio::io::AsyncRead for ObservedRead {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let result = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        if buf.filled().len() > before
            && let Some(observed) = self.observed.take()
        {
            observed.send(()).unwrap();
        }
        result
    }
}

#[tokio::test]
async fn cancelling_a_reader_waits_for_its_started_spool_write() {
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;

    let tasks = ShellTasks::default();
    let handle = start_task(&tasks, Some(ProjectId::new()), owner(), RunId::new());
    let held_task = handle.output.task.clone();
    let (locked, locked_receiver) = tokio::sync::oneshot::channel();
    let (release, release_receiver) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _guard = held_task.state.lock().unwrap();
        locked.send(()).unwrap();
        release_receiver.recv().unwrap();
    });
    locked_receiver.await.unwrap();
    let (mut writer, reader) = tokio::io::duplex(128);
    let (observed, observed_receiver) = tokio::sync::oneshot::channel();
    let token = CancellationToken::new();
    let mut reader = tokio::spawn(crate::bounded_process::read_limited(
        ObservedRead {
            inner: reader,
            observed: Some(observed),
        },
        MAX_READ_BYTES,
        Some((handle.output.clone(), "stdout")),
        token.clone(),
    ));
    writer.write_all(b"started").await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), observed_receiver)
        .await
        .unwrap()
        .unwrap();
    token.cancel();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut reader)
            .await
            .is_err()
    );
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), reader)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    holder.join().unwrap();
}

#[tokio::test]
async fn finishing_a_run_cancels_and_removes_its_background_handles() {
    let tasks = ShellTasks::default();
    let project = Some(ProjectId::new());
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);

    tasks.finish_run(run, false).await;

    assert!(handle.cancellation.is_cancelled());
    assert!(matches!(
        tasks.read(&handle.id, project, owner, run, 0, MAX_READ_BYTES),
        Err(ShellTaskAccessError::Missing)
    ));
}

#[tokio::test]
async fn stopping_a_project_only_cancels_outstanding_waking_commands() {
    let tasks = ShellTasks::default();
    let project = Some(ProjectId::new());
    let owner = owner();
    let foreground = start_task(&tasks, project, owner, RunId::new());
    let waking = tasks
        .start(
            project,
            (project, owner),
            (RunId::new(), ToolCallId::new()),
            tempfile::tempfile().unwrap(),
            "test command",
            true,
            Vec::new(),
        )
        .unwrap();
    tasks
        .stop_wakes(|scope, seat| scope == project && seat == owner)
        .await;

    assert!(!foreground.cancellation.is_cancelled());
    assert!(waking.cancellation.is_cancelled());
}

#[test]
fn live_output_shows_the_latest_output_of_the_running_call() {
    let tasks = ShellTasks::default();
    let (project, owner, run, call) = (None, owner(), RunId::new(), hull_core::ToolCallId::new());
    let handle = tasks
        .start(
            project,
            (project, owner),
            (run, call),
            tempfile::tempfile().unwrap(),
            "test command",
            false,
            Vec::new(),
        )
        .expect("register task");
    tasks.mark_running(&handle.id, None).expect("start task");
    assert_eq!(
        tasks.live_output(run, call).expect("running call").output,
        "",
        "a quiet command still reports that it is running"
    );
    handle
        .output
        .append("stdout", "é".repeat(MAX_READ_BYTES).as_bytes());
    handle.output.append("stdout", b"\nlatest line\n");

    let live = tasks.live_output(run, call).expect("running call");
    assert!(live.output.ends_with("latest line\n"));
    assert!(live.truncated);
    assert!(
        !live.output.contains('é'),
        "a partial retained line is withheld from the live view"
    );
    assert!(live.output.len() <= MAX_READ_BYTES);
    assert!(
        !live.output.starts_with('\u{FFFD}'),
        "a split character is dropped"
    );
    assert!(
        tasks
            .live_output(run, hull_core::ToolCallId::new())
            .is_none()
    );
    assert!(tasks.live_output(RunId::new(), call).is_none());
}

#[tokio::test]
async fn a_failed_shell_wake_save_stays_claimable_by_one_retry_owner() {
    let tasks = ShellTasks::default();
    let owner = owner();
    for _ in 0..2 {
        let run = RunId::new();
        let handle = tasks
            .start(
                None,
                (None, owner),
                (run, ToolCallId::new()),
                tempfile::tempfile().unwrap(),
                "true",
                true,
                vec![],
            )
            .unwrap();
        tasks.mark_running(&handle.id, None).unwrap();
        handle
            .output
            .append("stdout", "x".repeat(MAX_READ_BYTES).as_bytes());
        handle.output.append("stdout", b"\nexit summary\n");
        tasks.run_ended(run, false);
        tasks.finish(
            &handle.id,
            ShellTaskCompletion {
                status: "completed",
                exit_code: Some(0),
                detail: None,
                cleanup_complete: Some(true),
            },
        );
    }
    let claims = tasks.take_completions_for(owner, None);
    assert_eq!(claims.len(), 2);
    // A wake reports the end of long output, where the result and any error appear.
    assert!(claims.iter().all(|completion| {
        completion.output_truncated && completion.output.ends_with("exit summary\n")
    }));
    assert!(tasks.take_completions_for(owner, None).is_empty());
    tasks.finish_delivery(&claims[0].id, true);
    tasks.finish_delivery(&claims[1].id, false);
    assert!(!tasks.waiting_for(claims[0].run));
    assert!(tasks.waiting_for(claims[1].run));
    let failed = vec![claims[1].id.clone()];
    assert_eq!(tasks.own_retries(failed.clone()), failed);
    assert!(tasks.own_retries(failed).is_empty(), "one chain retries it");
    // A failed durable write leaves the completion available for the next store attempt.
    let retry = tasks.take_completions_for(owner, None);
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0].id, claims[1].id);
    let stop = tasks.stop_wakes(|_, seat| seat == owner);
    tokio::pin!(stop);
    assert!(futures_util::poll!(&mut stop).is_pending());
    tasks.finish_delivery(&retry[0].id, false);
    stop.await;
    assert!(tasks.take_completions_for(owner, None).is_empty());
}

#[test]
fn an_unannounced_wake_survives_retention_when_another_command_finishes() {
    let tasks = ShellTasks::default();
    let owner = owner();
    let finish = || {
        let run = RunId::new();
        let handle = tasks
            .start(
                None,
                (None, owner),
                (run, ToolCallId::new()),
                tempfile::tempfile().unwrap(),
                "true",
                true,
                vec![],
            )
            .unwrap();
        tasks.run_ended(run, false);
        assert!(tasks.finish(
            &handle.id,
            ShellTaskCompletion {
                status: "completed",
                exit_code: Some(0),
                detail: None,
                cleanup_complete: Some(true),
            }
        ));
        handle.id
    };
    let first = finish();
    let age = || {
        let task = tasks.tasks.lock().unwrap().get(&first).cloned().unwrap();
        task.state.lock().unwrap().retained_since =
            Some(std::time::Instant::now() - WAKE_TASK_RETENTION);
    };
    age();
    let second = finish();
    let completions = tasks.take_completions_for(owner, None);
    assert_eq!(completions.len(), 2);
    assert_eq!(completions[0].id, first);
    tasks.finish_delivery(&first, true);
    tasks.finish_delivery(&second, true);
    assert!(tasks.take_completions_for(owner, None).is_empty());
    finish();
    assert!(
        tasks
            .read(&first, None, owner, RunId::new(), 0, MAX_READ_BYTES)
            .is_ok()
    );
    age();
    let pending = finish();
    assert!(matches!(
        tasks.read(&first, None, owner, RunId::new(), 0, MAX_READ_BYTES),
        Err(ShellTaskAccessError::Missing)
    ));

    // Fill the registry without opening a thousand temp files.
    {
        let mut registry = tasks.tasks.lock().unwrap();
        let unread = registry.get(&pending).unwrap().clone();
        for i in registry.len()..MAX_REGISTERED_TASKS {
            registry.insert(i.to_string(), unread.clone());
        }
    }
    finish();
    let registry = tasks.tasks.lock().unwrap();
    assert_eq!(registry.len(), MAX_REGISTERED_TASKS);
    assert!(registry.contains_key(&pending));
    assert!(!registry.contains_key(&second));
}

#[test]
fn bounded_read_drops_only_an_incomplete_utf8_suffix() {
    assert_eq!(
        utf8_boundary_before("ok🦀".as_bytes(), "ok🦀".len()),
        "ok🦀".len()
    );
    assert_eq!(utf8_boundary_before(&[b'o', b'k', 0xF0, 0x9F], 4), 2);
}
