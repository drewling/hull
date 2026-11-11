use hull_core::{ProjectId, RunId, SeatId};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub(super) const MAX_ACTIVE_TASKS: usize = 128;
pub(super) const MAX_READ_BYTES: usize = 64 * 1024;
const MAX_RETAINED_OUTPUT_BYTES: usize = 64 * 1024;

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
    output: VecDeque<u8>,
    pending_output: HashMap<String, Vec<u8>>,
    base_offset: u64,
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
                output: VecDeque::new(),
                pending_output: HashMap::new(),
                base_offset: 0,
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
        active_permit: OwnedSemaphorePermit,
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
        state.active_permit = Some(active_permit);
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
            state.status = completion.status;
            state.exit_code = completion.exit_code;
            state.detail = completion.detail;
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
        let gap = after_offset < state.base_offset;
        let requested_start = after_offset.max(state.base_offset).min(state.next_offset);
        let requested_start_index = usize::try_from(requested_start - state.base_offset)
            .map_err(|_| ShellTaskAccessError::Unavailable)?;
        let retained = state.output.iter().copied().collect::<Vec<_>>();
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
            next_offset: state.base_offset.saturating_add(end_index as u64),
            gap,
        })
    }

    pub(super) async fn cancel(
        &self,
        id: &str,
        project: ProjectId,
        owner: SeatId,
        run: RunId,
    ) -> Result<ShellTaskView, ShellTaskAccessError> {
        let task = self.lookup(id, project, owner, run)?;
        task.cancellation.cancel();
        let mut join = task.join.lock().await;
        if let Some(join) = join.take() {
            if let Err(error) = join.await {
                tracing::warn!(
                    cancelled = error.is_cancelled(),
                    "shell task join failed during cancellation"
                );
            }
        }
        drop(join);
        self.read(id, project, owner, run, 0, MAX_READ_BYTES)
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
            if let Some(join) = join.take() {
                if let Err(error) = join.await {
                    tracing::warn!(
                        cancelled = error.is_cancelled(),
                        "shell task join failed during run cleanup"
                    );
                }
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
            if let Some(join) = join.take() {
                if let Err(error) = join.await {
                    tracing::warn!(
                        cancelled = error.is_cancelled(),
                        "shell task join failed during shutdown"
                    );
                }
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
        let pending = state.pending_output.entry(stream.to_owned()).or_default();
        pending.extend_from_slice(bytes);
        let complete_len = complete_utf8_prefix_len(pending);
        if complete_len == 0 {
            return;
        }
        let complete = pending.drain(..complete_len).collect::<Vec<_>>();
        append_output_bytes(&mut state, stream, &complete);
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
    let prefix = format!("[{stream}] ");
    let chunk_len = prefix.len().saturating_add(bytes.len());
    state
        .output
        .extend(prefix.bytes().chain(bytes.iter().copied()));
    state.next_offset = state.next_offset.saturating_add(chunk_len as u64);

    let overflow = state.output.len().saturating_sub(MAX_RETAINED_OUTPUT_BYTES);
    if overflow > 0 {
        let retained = state.output.iter().copied().collect::<Vec<_>>();
        let trim = utf8_boundary_at_or_after(&retained, overflow);
        for _ in 0..trim {
            state.output.pop_front();
        }
        state.base_offset = state.base_offset.saturating_add(trim as u64);
    }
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

fn utf8_boundary_at_or_after(bytes: &[u8], target: usize) -> usize {
    let target = target.min(bytes.len());
    let mut boundary = 0;
    while boundary < target {
        boundary = next_utf8_unit_end(bytes, boundary);
    }
    boundary
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ShellTaskAccessError {
    Missing,
    Denied,
    Unavailable,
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
            .start(project, owner, run)
            .expect("register background task");
        let permit = tasks
            .active_slots
            .clone()
            .try_acquire_owned()
            .expect("test task is within active capacity");
        tasks
            .mark_running(&handle.id, permit)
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
            .start(project, owner, run)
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
            .mark_running(&queued.id, permit)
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
            .start(project, owner, run)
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
            .append("stdout", &vec![b'x'; MAX_RETAINED_OUTPUT_BYTES + 100]);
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
        assert!(view.gap);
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
    fn ring_gap_trimming_does_not_leave_a_partial_utf8_character() {
        let tasks = ShellTasks::default();
        let project = ProjectId::new();
        let owner = owner();
        let run = RunId::new();
        let handle = start_task(&tasks, project, owner, run);
        handle.output.append("stdout", "🦀".as_bytes());
        handle
            .output
            .append("stdout", &vec![b'x'; MAX_RETAINED_OUTPUT_BYTES - 12]);

        let view = tasks
            .read(&handle.id, project, owner, run, 0, MAX_READ_BYTES)
            .unwrap();
        assert!(view.gap);
        assert!(view.output.starts_with("[stdout] "));
        assert!(!view.output.contains('\u{FFFD}'));
        assert_eq!(
            view.next_offset,
            handle.output.task.state.lock().unwrap().next_offset
        );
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
