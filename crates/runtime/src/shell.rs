use hull_core::{ProjectId, RunId, SeatId};
use std::{
    collections::HashMap,
    os::unix::fs::FileExt,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub(super) const MAX_ACTIVE_TASKS: usize = 128;
pub(super) const MAX_READ_BYTES: usize = 64 * 1024;

#[derive(Clone)]
pub(super) struct ShellTaskOutput {
    task: Arc<ShellTask>,
}

pub(super) struct ShellTaskCompletion {
    pub status: &'static str,
    pub exit_code: Option<i32>,
    pub detail: Option<String>,
    pub cleanup_complete: Option<bool>,
}

struct ShellTaskState {
    status: &'static str,
    exit_code: Option<i32>,
    detail: Option<String>,
    cleanup_complete: Option<bool>,
    output: std::fs::File,
    output_failed: bool,
    pending_output: HashMap<String, Vec<u8>>,
    next_offset: u64,
    active_permit: Option<OwnedSemaphorePermit>,
}

struct ShellTask {
    project: ProjectId,
    owner: SeatId,
    run: RunId,
    cancellation: CancellationToken,
    state: Mutex<ShellTaskState>,
    join: AsyncMutex<Option<JoinHandle<()>>>,
}

pub(super) struct ShellTasks {
    tasks: Mutex<HashMap<String, Arc<ShellTask>>>,
    active_slots: Arc<Semaphore>,
}

impl Default for ShellTasks {
    fn default() -> Self {
        Self {
            tasks: Mutex::new(HashMap::new()),
            active_slots: Arc::new(Semaphore::new(MAX_ACTIVE_TASKS)),
        }
    }
}

pub(super) struct ShellTaskHandle {
    pub id: String,
    pub output: ShellTaskOutput,
    pub cancellation: CancellationToken,
}

pub(super) struct ShellTaskView {
    pub id: String,
    pub status: &'static str,
    pub exit_code: Option<i32>,
    pub detail: Option<String>,
    pub cleanup_complete: Option<bool>,
    pub output: String,
    pub next_offset: u64,
    pub has_more: bool,
    pub gap: bool,
}

impl ShellTasks {
    pub(super) async fn acquire_active_slot(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<OwnedSemaphorePermit, ShellTaskAdmissionError> {
        let result = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(ShellTaskAdmissionError::Cancelled),
            result = self.active_slots.clone().acquire_owned() => result,
        };
        let permit = result.map_err(|_| ShellTaskAdmissionError::Unavailable)?;
        if cancellation.is_cancelled() {
            return Err(ShellTaskAdmissionError::Cancelled);
        }
        Ok(permit)
    }

    pub(super) fn start(
        &self,
        project: ProjectId,
        owner: SeatId,
        run: RunId,
        output: std::fs::File,
    ) -> Result<ShellTaskHandle, ()> {
        let mut tasks = self.tasks.lock().map_err(|_| ())?;
        let id = hull_core::CommandId::new().to_string();
        let task = Arc::new(ShellTask {
            project,
            owner,
            run,
            cancellation: CancellationToken::new(),
            state: Mutex::new(ShellTaskState {
                status: "queued",
                exit_code: None,
                detail: None,
                cleanup_complete: None,
                output,
                output_failed: false,
                pending_output: HashMap::new(),
                next_offset: 0,
                active_permit: None,
            }),
            join: AsyncMutex::new(None),
        });
        tasks.insert(id.clone(), task.clone());
        Ok(ShellTaskHandle {
            id,
            output: ShellTaskOutput { task: task.clone() },
            cancellation: task.cancellation.clone(),
        })
    }

    pub(super) fn mark_running(
        &self,
        id: &str,
        active_permit: Option<OwnedSemaphorePermit>,
    ) -> Result<(), ShellTaskAdmissionError> {
        let tasks = self
            .tasks
            .lock()
            .map_err(|_| ShellTaskAdmissionError::Unavailable)?;
        let task = tasks.get(id).ok_or(ShellTaskAdmissionError::Unavailable)?;
        if task.cancellation.is_cancelled() {
            return Err(ShellTaskAdmissionError::Cancelled);
        }
        let mut state = task
            .state
            .lock()
            .map_err(|_| ShellTaskAdmissionError::Unavailable)?;
        if state.status != "queued" || task.cancellation.is_cancelled() {
            return Err(if task.cancellation.is_cancelled() {
                ShellTaskAdmissionError::Cancelled
            } else {
                ShellTaskAdmissionError::Unavailable
            });
        }
        state.status = "running";
        state.active_permit = active_permit;
        Ok(())
    }

    pub(super) async fn attach(&self, id: &str, join: JoinHandle<()>) -> Result<(), ()> {
        let task = self
            .tasks
            .lock()
            .map_err(|_| ())?
            .get(id)
            .cloned()
            .ok_or(())?;
        *task.join.lock().await = Some(join);
        Ok(())
    }

    pub(super) fn finish(&self, id: &str, completion: ShellTaskCompletion) {
        let Ok(tasks) = self.tasks.lock() else {
            return;
        };
        let Some(task) = tasks.get(id) else {
            return;
        };
        if let Ok(mut state) = task.state.lock() {
            flush_pending_output(&mut state);
            state.status = if state.output_failed {
                "failed"
            } else {
                completion.status
            };
            state.exit_code = completion.exit_code;
            state.detail = if state.output_failed {
                Some("shell output could not be retained; command outcome may be unknown".into())
            } else {
                completion.detail
            };
            state.cleanup_complete = completion.cleanup_complete;
            let active_permit = state.active_permit.take();
            drop(state);
            drop(active_permit);
        }
    }

    pub(super) fn read(
        &self,
        id: &str,
        project: ProjectId,
        owner: SeatId,
        run: RunId,
        after_offset: u64,
        max_bytes: usize,
    ) -> Result<ShellTaskView, ShellTaskAccessError> {
        let task = self.lookup(id, project, owner, run)?;
        let state = task
            .state
            .lock()
            .map_err(|_| ShellTaskAccessError::Unavailable)?;
        if state.output_failed {
            return Err(ShellTaskAccessError::OutputUnavailable);
        }
        let requested_start = after_offset.min(state.next_offset);
        let buffer_start = requested_start.saturating_sub(3);
        let requested_start_index = usize::try_from(requested_start - buffer_start)
            .map_err(|_| ShellTaskAccessError::Unavailable)?;
        let available = state.next_offset.saturating_sub(buffer_start);
        let size = usize::try_from(available.min((MAX_READ_BYTES + 7) as u64))
            .map_err(|_| ShellTaskAccessError::Unavailable)?;
        let mut retained = vec![0; size];
        state
            .output
            .read_exact_at(&mut retained, buffer_start)
            .map_err(|_| ShellTaskAccessError::OutputUnavailable)?;
        let start_index = utf8_boundary_before(&retained, requested_start_index);
        let limit = max_bytes.min(MAX_READ_BYTES);
        let limit_end = start_index.saturating_add(limit).min(retained.len());
        let mut end_index = start_index;
        while end_index < retained.len() {
            let next = next_utf8_unit_end(&retained, end_index);
            if next > limit_end && end_index > start_index {
                break;
            }
            end_index = next;
            if end_index >= limit_end {
                break;
            }
        }
        let bytes = &retained[start_index..end_index];
        Ok(ShellTaskView {
            id: id.to_owned(),
            status: state.status,
            exit_code: state.exit_code,
            detail: state.detail.clone(),
            cleanup_complete: state.cleanup_complete,
            output: String::from_utf8_lossy(bytes).into_owned(),
            next_offset: buffer_start.saturating_add(end_index as u64),
            has_more: buffer_start.saturating_add(end_index as u64) < state.next_offset,
            gap: false,
        })
    }

    pub(super) async fn cancel(
        self: &Arc<Self>,
        id: &str,
        project: ProjectId,
        owner: SeatId,
        run: RunId,
    ) -> Result<ShellTaskView, ShellTaskAccessError> {
        let task = self.lookup(id, project, owner, run)?;
        task.cancellation.cancel();
        let mut join = task.join.lock().await;
        if let Some(join) = join.take()
            && let Err(error) = join.await
        {
            tracing::warn!(
                cancelled = error.is_cancelled(),
                "shell task join failed during cancellation"
            );
        }
        drop(join);
        let manager = self.clone();
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || {
            manager.read(&id, project, owner, run, 0, MAX_READ_BYTES)
        })
        .await
        .map_err(|_| ShellTaskAccessError::Unavailable)?
    }

    pub(super) async fn finish_run(&self, run: RunId) {
        let tasks = self
            .tasks
            .lock()
            .map(|tasks| {
                tasks
                    .iter()
                    .filter(|(_, task)| task.run == run)
                    .map(|(id, task)| (id.clone(), task.clone()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for (_, task) in &tasks {
            task.cancellation.cancel();
        }
        for (_, task) in &tasks {
            let mut join = task.join.lock().await;
            if let Some(join) = join.take()
                && let Err(error) = join.await
            {
                tracing::warn!(
                    cancelled = error.is_cancelled(),
                    "shell task join failed during run cleanup"
                );
            }
        }
        if let Ok(mut registered) = self.tasks.lock() {
            for (id, _) in tasks {
                registered.remove(&id);
            }
        }
    }

    pub(super) async fn shutdown(&self) {
        let tasks = self
            .tasks
            .lock()
            .map(|tasks| tasks.values().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        for task in &tasks {
            task.cancellation.cancel();
        }
        for task in tasks {
            let mut join = task.join.lock().await;
            if let Some(join) = join.take()
                && let Err(error) = join.await
            {
                tracing::warn!(
                    cancelled = error.is_cancelled(),
                    "shell task join failed during shutdown"
                );
            }
        }
    }

    fn lookup(
        &self,
        id: &str,
        project: ProjectId,
        owner: SeatId,
        run: RunId,
    ) -> Result<Arc<ShellTask>, ShellTaskAccessError> {
        let tasks = self
            .tasks
            .lock()
            .map_err(|_| ShellTaskAccessError::Unavailable)?;
        let task = tasks
            .get(id)
            .cloned()
            .ok_or(ShellTaskAccessError::Missing)?;
        if task.project != project || task.owner != owner || task.run != run {
            return Err(ShellTaskAccessError::Denied);
        }
        Ok(task)
    }
}

impl ShellTaskOutput {
    pub(super) fn append(&self, stream: &str, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let Ok(mut state) = self.task.state.lock() else {
            return;
        };
        // An aborted reader may have a blocking write queued after task completion.
        if state.status != "running" {
            return;
        }
        let pending = state.pending_output.entry(stream.to_owned()).or_default();
        pending.extend_from_slice(bytes);
        let complete_len = complete_utf8_prefix_len(pending);
        if complete_len == 0 {
            return;
        }
        let complete = pending.drain(..complete_len).collect::<Vec<_>>();
        append_output_bytes(&mut state, stream, &complete);
    }

    pub(super) fn fail_output(&self) {
        self.task.cancellation.cancel();
        if let Ok(mut state) = self.task.state.lock() {
            state.output_failed = true;
        }
    }

    pub(super) fn output_failed(&self) -> bool {
        self.task
            .state
            .lock()
            .map_or(true, |state| state.output_failed)
    }

    pub(super) fn set_exit_code(&self, exit_code: Option<i32>) {
        if let Ok(mut state) = self.task.state.lock() {
            state.exit_code = exit_code;
        }
    }

    pub(super) fn exit_code(&self) -> Option<i32> {
        self.task
            .state
            .lock()
            .ok()
            .and_then(|state| state.exit_code)
    }

    pub(super) fn set_cleanup_complete(&self, cleanup_complete: bool) {
        if let Ok(mut state) = self.task.state.lock() {
            state.cleanup_complete = Some(cleanup_complete);
        }
    }

    pub(super) fn cleanup_complete(&self) -> Option<bool> {
        self.task
            .state
            .lock()
            .ok()
            .and_then(|state| state.cleanup_complete)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ShellTaskAdmissionError {
    Cancelled,
    Unavailable,
}

fn complete_utf8_prefix_len(bytes: &[u8]) -> usize {
    let mut offset = 0;
    while offset < bytes.len() {
        match std::str::from_utf8(&bytes[offset..]) {
            Ok(_) => return bytes.len(),
            Err(error) => {
                offset += error.valid_up_to();
                match error.error_len() {
                    Some(length) => offset += length,
                    None => return offset,
                }
            }
        }
    }
    offset
}

fn append_output_bytes(state: &mut ShellTaskState, stream: &str, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    if state.output_failed {
        return;
    }
    let prefix = format!("[{stream}] ");
    let offset = state.next_offset;
    let body_offset = offset.saturating_add(prefix.len() as u64);
    if state
        .output
        .write_all_at(prefix.as_bytes(), offset)
        .is_err()
        || state.output.write_all_at(bytes, body_offset).is_err()
    {
        state.output_failed = true;
        return;
    }
    state.next_offset = body_offset.saturating_add(bytes.len() as u64);
}

fn flush_pending_output(state: &mut ShellTaskState) {
    for stream in ["stdout", "stderr"] {
        if let Some(bytes) = state.pending_output.remove(stream) {
            append_output_bytes(state, stream, &bytes);
        }
    }
    let other_streams = std::mem::take(&mut state.pending_output);
    for (stream, bytes) in other_streams {
        append_output_bytes(state, &stream, &bytes);
    }
}

fn next_utf8_unit_end(bytes: &[u8], start: usize) -> usize {
    let width = match bytes[start] {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => 1,
    };
    let end = start.saturating_add(width).min(bytes.len());
    if width == 1 {
        return end;
    }
    match std::str::from_utf8(&bytes[start..end]) {
        Ok(_) => end,
        Err(error) => error
            .error_len()
            .map_or(end, |length| start + length.min(end - start)),
    }
}

fn utf8_boundary_before(bytes: &[u8], target: usize) -> usize {
    let target = target.min(bytes.len());
    let mut boundary = 0;
    while boundary < target {
        let next = next_utf8_unit_end(bytes, boundary);
        if next >= target {
            return if next == target { target } else { boundary };
        }
        boundary = next;
    }
    boundary
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ShellTaskAccessError {
    Missing,
    Denied,
    Unavailable,
    OutputUnavailable,
}

#[cfg(test)]
mod tests {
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
            .start(project, owner, run, tempfile::tempfile().unwrap())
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
            .start(project, owner, run, tempfile::tempfile().unwrap())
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

    #[test]
    fn foreground_task_does_not_consume_or_wait_for_background_capacity() {
        let tasks = ShellTasks::default();
        let project = ProjectId::new();
        let owner = owner();
        let run = RunId::new();
        let _handles = (0..MAX_ACTIVE_TASKS)
            .map(|_| start_task(&tasks, project, owner, run))
            .collect::<Vec<_>>();
        assert_eq!(tasks.active_slots.available_permits(), 0);
        let foreground = tasks
            .start(project, owner, run, tempfile::tempfile().unwrap())
            .unwrap();
        tasks.mark_running(&foreground.id, None).unwrap();
        assert_eq!(
            tasks
                .read(&foreground.id, project, owner, run, 0, MAX_READ_BYTES)
                .unwrap()
                .status,
            "running"
        );
        assert_eq!(tasks.active_slots.available_permits(), 0);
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
            .start(project, owner, run, tempfile::tempfile().unwrap())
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
    fn split_stream_chunks_stay_independent_and_terminal_bytes_are_visible() {
        let tasks = ShellTasks::default();
        let project = ProjectId::new();
        let owner = owner();
        let run = RunId::new();
        let handle = start_task(&tasks, project, owner, run);

        handle.output.append("stdout", &[0xE2]);
        handle.output.append("stderr", b"ready");
        handle.output.append("stdout", &[0x82]);
        let before_completion = tasks
            .read(&handle.id, project, owner, run, 0, MAX_READ_BYTES)
            .unwrap();
        assert!(before_completion.output.contains("[stderr] ready"));
        assert!(!before_completion.output.contains("\u{FFFD}"));

        handle.output.append("stdout", &[0xAC]);
        handle.output.append("stderr", &[0xFF, b'!', 0xE2, 0x82]);
        let before_eof = tasks
            .read(&handle.id, project, owner, run, 0, MAX_READ_BYTES)
            .unwrap();
        assert!(before_eof.output.contains("[stdout] €"));
        assert!(before_eof.output.contains("[stderr] �!"));
        assert!(!before_eof.output.contains("\u{FFFD}\u{FFFD}"));

        tasks.finish(
            &handle.id,
            ShellTaskCompletion {
                status: "completed",
                exit_code: Some(0),
                detail: None,
                cleanup_complete: Some(true),
            },
        );
        let after_eof = tasks
            .read(&handle.id, project, owner, run, 0, MAX_READ_BYTES)
            .unwrap();
        assert!(after_eof.output.ends_with("[stderr] �"));
        assert_eq!(after_eof.next_offset, 48);
        assert_eq!(after_eof.status, "completed");
    }

    #[test]
    fn read_pages_keep_utf8_characters_whole_and_advance_tiny_pages() {
        let tasks = ShellTasks::default();
        let project = ProjectId::new();
        let owner = owner();
        let run = RunId::new();
        let handle = start_task(&tasks, project, owner, run);
        handle.output.append("stdout", "aébc".as_bytes());

        let first = tasks.read(&handle.id, project, owner, run, 0, 11).unwrap();
        assert_eq!(first.output, "[stdout] a");
        assert_eq!(first.next_offset, 10);

        let tiny = tasks
            .read(&handle.id, project, owner, run, first.next_offset, 1)
            .unwrap();
        assert_eq!(tiny.output, "é");
        assert_eq!(tiny.next_offset, 12);

        let from_inside_character = tasks.read(&handle.id, project, owner, run, 11, 1).unwrap();
        assert_eq!(from_inside_character.output, "é");
        assert_eq!(from_inside_character.next_offset, 12);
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
            run_bounded_process_with_output(config, &context, worker_cancellation, Some(output))
                .await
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

    #[test]
    fn delayed_output_after_completion_does_not_change_the_record() {
        let tasks = ShellTasks::default();
        let project = ProjectId::new();
        let owner = owner();
        let run = RunId::new();
        let handle = start_task(&tasks, project, owner, run);
        tasks.finish(
            &handle.id,
            ShellTaskCompletion {
                status: "cancelled",
                exit_code: None,
                detail: None,
                cleanup_complete: Some(true),
            },
        );
        handle.output.append("stdout", b"late");
        let view = tasks
            .read(&handle.id, project, owner, run, 0, MAX_READ_BYTES)
            .unwrap();
        assert_eq!(view.status, "cancelled");
        assert!(view.output.is_empty());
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
}
