use super::*;
use hull_core::{RunId, SeatId};

fn owner() -> SeatId {
    SeatId::new()
}

fn start_task(
    tasks: &ShellTasks,
    project: ProjectId,
    owner: SeatId,
    run: RunId,
) -> ShellTaskHandle {
    let handle = tasks
        .start(project, owner, run, tempfile::tempfile().unwrap(), false)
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

#[tokio::test]
async fn background_task_admission_waits_for_capacity_and_keeps_completed_reads() {
    let tasks = ShellTasks::default();
    let project = ProjectId::new();
    let owner = owner();
    let run = RunId::new();
    let handles = (0..MAX_ACTIVE_TASKS)
        .map(|_| start_task(&tasks, project, owner, run))
        .collect::<Vec<_>>();
    assert_eq!(tasks.active_slots.available_permits(), 0);
    let queued = tasks
        .start(project, owner, run, tempfile::tempfile().unwrap(), false)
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
    let project = ProjectId::new();
    let owner = owner();
    let run = RunId::new();
    let _handles = (0..MAX_ACTIVE_TASKS)
        .map(|_| start_task(&tasks, project, owner, run))
        .collect::<Vec<_>>();
    let queued = tasks
        .start(project, owner, run, tempfile::tempfile().unwrap(), false)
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
    let project = ProjectId::new();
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
    let project = ProjectId::new();
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);

    assert!(matches!(
        tasks.read(&handle.id, ProjectId::new(), owner, run, 0, MAX_READ_BYTES),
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
    let project = ProjectId::new();
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);
    handle.output.append("stdout", "🦀".as_bytes());
    handle.output.append("stdout", &vec![b'x'; MAX_READ_BYTES]);

    let view = tasks
        .read(&handle.id, project, owner, run, 0, MAX_READ_BYTES)
        .unwrap();
    assert!(!view.gap);
    assert!(view.output.starts_with("[stdout] 🦀"));
    assert!(!view.output.contains('\u{FFFD}'));
    assert!(view.next_offset < handle.output.task.state.lock().unwrap().next_offset);
}

#[test]
fn paged_output_survives_rereads_cursor_changes_and_later_appends() {
    use std::io::{Seek as _, SeekFrom};

    let tasks = ShellTasks::default();
    let project = ProjectId::new();
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);

    let initial = format!("head|é|界|🦀|{}|tail", "x".repeat(MAX_READ_BYTES + 17));
    handle.output.append("stdout", initial.as_bytes());
    {
        let mut state = handle.output.task.state.lock().unwrap();
        state.output.seek(SeekFrom::Start(4096)).unwrap();
    }
    let first = tasks.read(&handle.id, project, owner, run, 0, 11).unwrap();
    assert_eq!(first.output, "[stdout] he");
    assert!(first.has_more);
    assert!(!first.gap);

    let mut assembled = first.output.clone();
    let mut offset = first.next_offset;
    let mut expected = format!("[stdout] {initial}");
    let budgets = [1, 2, 3, 5, MAX_READ_BYTES];
    let mut page_index = 0;

    for (stream, text) in [("stderr", "later|λ|🦀"), ("stdout", "end|é|界")] {
        {
            let mut state = handle.output.task.state.lock().unwrap();
            state.output.seek(SeekFrom::Start(4096)).unwrap();
        }
        handle.output.append(stream, text.as_bytes());
        expected.push_str(&format!("[{stream}] {text}"));

        let reread = tasks.read(&handle.id, project, owner, run, 0, 11).unwrap();
        assert_eq!(reread.output, first.output);
        assert_eq!(reread.next_offset, first.next_offset);
        assert!(!reread.gap);

        loop {
            {
                let mut state = handle.output.task.state.lock().unwrap();
                state.output.seek(SeekFrom::Start(8192)).unwrap();
            }
            let page = tasks
                .read(
                    &handle.id,
                    project,
                    owner,
                    run,
                    offset,
                    budgets[page_index % budgets.len()],
                )
                .unwrap();
            page_index += 1;
            assert!(!page.gap);
            assert!(!page.output.contains('\u{FFFD}'));
            assert!(!page.output.is_empty());
            assert!(page.next_offset > offset);

            assembled.push_str(&page.output);
            offset = page.next_offset;
            if !page.has_more {
                break;
            }
        }

        assert_eq!(assembled, expected);
        let end = tasks
            .read(&handle.id, project, owner, run, offset, MAX_READ_BYTES)
            .unwrap();
        assert!(end.output.is_empty());
        assert_eq!(end.next_offset, offset);
        assert!(!end.has_more);
        assert!(!end.gap);
    }
}

#[test]
fn truncated_retained_output_is_reported_instead_of_a_short_page() {
    let tasks = ShellTasks::default();
    let project = ProjectId::new();
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);

    handle.output.append("stdout", b"retained output");
    let original = tasks
        .read(&handle.id, project, owner, run, 0, MAX_READ_BYTES)
        .unwrap();
    assert_eq!(original.output, "[stdout] retained output");
    assert!(!original.has_more);
    assert!(!original.gap);

    handle
        .output
        .task
        .state
        .lock()
        .unwrap()
        .output
        .set_len(original.next_offset - 1)
        .unwrap();

    assert!(matches!(
        tasks.read(&handle.id, project, owner, run, 0, MAX_READ_BYTES),
        Err(ShellTaskAccessError::OutputUnavailable)
    ));
}

#[tokio::test]
async fn failed_spool_terminates_a_no_timeout_process_ignoring_broken_pipe() {
    use crate::bounded_process::{
        ProcessAuthority, ProcessRunConfig, run_bounded_process_with_output,
    };
    let root = tempfile::tempdir().unwrap();
    let tasks = ShellTasks::default();
    let project = ProjectId::new();
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);
    handle.output.task.state.lock().unwrap().output = std::fs::File::open("/dev/null").unwrap();
    let context = hull_core::RunContext {
        run,
        owner,
        target: hull_core::RunTarget::Project {
            project,
            task: hull_core::TaskId::new(),
        },
    };
    let config = ProcessRunConfig {
        authority: ProcessAuthority::Project(project),
        root: root.path().to_path_buf(),
        executable: "/bin/sh".into(),
        fixed_args: vec![
            "-c".into(),
            "trap '' PIPE; printf x || :; exec /bin/sleep 100000".into(),
        ]
        .into(),
        stdin_data: None,
        timeout: None,
        environment: Vec::new(),
        max_input_bytes: 0,
        max_output_bytes: MAX_READ_BYTES,
        capture_error_output: false,
    };
    let cancellation = handle.cancellation.clone();
    let output = handle.output.clone();
    let worker_cancellation = cancellation.clone();
    let mut worker = tokio::spawn(async move {
        run_bounded_process_with_output(config, &context, worker_cancellation, Some(output)).await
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
    let handle = start_task(&tasks, ProjectId::new(), owner(), RunId::new());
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
    let project = ProjectId::new();
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);
    let retained_file = tempfile::NamedTempFile::new().unwrap();
    let readonly = std::fs::File::open(retained_file.path()).unwrap();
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
    let handle = start_task(&tasks, ProjectId::new(), owner(), RunId::new());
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
    let project = ProjectId::new();
    let owner = owner();
    let run = RunId::new();
    let handle = start_task(&tasks, project, owner, run);

    tasks.finish_run(run).await;

    assert!(handle.cancellation.is_cancelled());
    assert!(matches!(
        tasks.read(&handle.id, project, owner, run, 0, MAX_READ_BYTES),
        Err(ShellTaskAccessError::Missing)
    ));
}
