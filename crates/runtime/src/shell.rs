use hull_core::{ProjectId, RunId, SeatId};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
#[cfg(windows)]
use std::io::{Read as _, Write as _};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
use tokio::{
    sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub(super) const MAX_ACTIVE_TASKS: usize = 128;
pub(super) const MAX_READ_BYTES: usize = 64 * 1024;
const WAKE_TASK_RETENTION: std::time::Duration = std::time::Duration::from_secs(60 * 60);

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
    // Private spool: all I/O holds the task state mutex. Windows reads and
    // writes move its cursor; do not introduce an independent cursor user
    // or duplicate the file handle outside that mutex.
    output: std::fs::File,
    output_failed: bool,
    pending_output: HashMap<String, Vec<u8>>,
    next_offset: u64,
    active_permit: Option<OwnedSemaphorePermit>,
    finished_at: Option<std::time::Instant>,
}

struct ShellTask {
    project: ProjectId,
    owner: SeatId,
    run: RunId,
    /// Outlives its run and wakes its seat once when it finishes.
    wake: bool,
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
        wake: bool,
    ) -> Result<ShellTaskHandle, ()> {
        let mut tasks = self.tasks.lock().map_err(|_| ())?;
        let id = hull_core::CommandId::new().to_string();
        let task = Arc::new(ShellTask {
            project,
            owner,
            run,
            wake,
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
                finished_at: None,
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

    /// Records the outcome and returns the final status and exit code.
    pub(super) fn finish(
        &self,
        id: &str,
        completion: ShellTaskCompletion,
    ) -> Option<(&'static str, Option<i32>)> {
        let Ok(mut tasks) = self.tasks.lock() else {
            return None;
        };
        // A finished waking task stays readable after its run ends, for a while.
        tasks.retain(|_, task| {
            !task.wake
                || task.state.lock().map_or(true, |state| {
                    state
                        .finished_at
                        .is_none_or(|at| at.elapsed() < WAKE_TASK_RETENTION)
                })
        });
        let task = tasks.get(id)?;
        let mut state = task.state.lock().ok()?;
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
        state.finished_at = Some(std::time::Instant::now());
        let ended = (state.status, state.exit_code);
        let active_permit = state.active_permit.take();
        drop(state);
        drop(active_permit);
        Some(ended)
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
        #[cfg(unix)]
        state
            .output
            .read_exact_at(&mut retained, buffer_start)
            .map_err(|_| ShellTaskAccessError::OutputUnavailable)?;
        #[cfg(windows)]
        if !retained.is_empty() {
            seek_log_output(&state.output, buffer_start)
                .and_then(|mut output| output.read_exact(&mut retained))
                .map_err(|_| ShellTaskAccessError::OutputUnavailable)?;
        }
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
                    .filter(|(_, task)| task.run == run && !task.wake)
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
        if task.project != project || task.owner != owner || (task.run != run && !task.wake) {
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

#[cfg(windows)]
fn seek_log_output(mut output: &std::fs::File, offset: u64) -> std::io::Result<&std::fs::File> {
    loop {
        match std::io::Seek::seek(&mut output, std::io::SeekFrom::Start(offset)) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            result => return result.map(|_| output),
        }
    }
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
    #[cfg(unix)]
    let output_failed = state
        .output
        .write_all_at(prefix.as_bytes(), offset)
        .is_err()
        || state.output.write_all_at(bytes, body_offset).is_err();
    #[cfg(windows)]
    let output_failed = seek_log_output(&state.output, offset)
        .and_then(|mut output| {
            output.write_all(prefix.as_bytes())?;
            output.write_all(bytes)
        })
        .is_err();
    if output_failed {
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
mod tests;
