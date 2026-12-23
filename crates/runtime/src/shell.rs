use hull_core::{ProjectId, RunId, SeatId, ToolCallId};
use std::{
    collections::HashMap,
    os::unix::fs::FileExt,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::{
    sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub(super) const MAX_ACTIVE_TASKS: usize = 128;
pub(super) const MAX_READ_BYTES: usize = 64 * 1024;
/// What a command's result keeps of output longer than one read. Errors end up last.
const RESULT_HEAD_BYTES: usize = 8 * 1024;
const RESULT_TAIL_BYTES: usize = 24 * 1024;
// Each registered command holds an open output file, even when delivery fails.
const MAX_REGISTERED_TASKS: usize = 1024;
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

/// A finished waking command, as its seat is told about it.
pub(super) struct ShellCompletion {
    pub id: String,
    /// The run that started the command.
    pub run: RunId,
    /// The tool call that started this command. Its eventual result is attached to this call.
    pub call: ToolCallId,
    pub command: String,
    pub status: &'static str,
    pub exit_code: Option<i32>,
    pub output_bytes: u64,
    pub output: String,
    pub output_truncated: bool,
    pub output_unavailable: bool,
    pub detail: Option<String>,
}

struct ShellTaskState {
    /// Outlives its run and wakes its seat once when it finishes.
    wake: bool,
    /// A waiting message moved this foreground command to the background, so stopping the run
    /// that was waiting for it still stops it.
    moved: bool,
    /// The originating run has ended, so its seat may be told about this command.
    run_over: bool,
    /// The seat was stopped, or was already told, so nothing more announces this command.
    announced: bool,
    /// A retry chain owns saving this completion after a failed write.
    retrying: bool,
    /// Its message is being saved, so the request it serves is still owed an answer. Cancelled
    /// once that save settles, saved or not.
    saving: Option<CancellationToken>,
    status: &'static str,
    exit_code: Option<i32>,
    detail: Option<String>,
    cleanup_complete: Option<bool>,
    output: std::fs::File,
    output_failed: bool,
    pending_output: HashMap<String, Vec<u8>>,
    /// Bytes held until they can no longer begin a secret split across reads.
    redaction_pending: HashMap<String, Vec<u8>>,
    redactions: Vec<Vec<u8>>,
    next_offset: u64,
    /// Stream of the last bytes written and whether they ended a line, so labels appear only on switches.
    last_stream: String,
    at_line_start: bool,
    active_permit: Option<OwnedSemaphorePermit>,
    /// Set when the command finishes and reset once its completion message is saved; retention
    /// counts from here.
    retained_since: Option<std::time::Instant>,
}

impl ShellTaskState {
    fn outstanding(&self) -> bool {
        self.wake && (self.retained_since.is_none() || !self.announced || self.saving.is_some())
    }
}

struct ShellTask {
    // A command can target another project. Its originating seat still owns the wake.
    owner_project: Option<ProjectId>,
    project: Option<ProjectId>,
    owner: SeatId,
    run: RunId,
    call: ToolCallId,
    command: String,
    started: std::time::Instant,
    cancellation: CancellationToken,
    state: Mutex<ShellTaskState>,
    join: AsyncMutex<Option<JoinHandle<()>>>,
}

impl ShellTask {
    /// Stopping the command wakes nobody, even if it finishes before it notices.
    fn suppress_wake(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.announced = true;
        }
    }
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

/// What a `shell` call has printed so far, for showing it while the command runs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiveShellOutput {
    /// Time since the call started the command.
    pub elapsed: std::time::Duration,
    /// The latest complete retained output lines, at most one read page long.
    pub output: String,
    /// Earlier output was left out of this live view.
    pub truncated: bool,
}

pub(super) struct ShellTaskView {
    pub id: String,
    pub command: String,
    pub status: &'static str,
    pub exit_code: Option<i32>,
    pub detail: Option<String>,
    pub cleanup_complete: Option<bool>,
    /// Everything retained so far, so empty output reads differently from unavailable output.
    pub output_bytes: u64,
    pub output: String,
    pub next_offset: u64,
    pub has_more: bool,
    pub gap: bool,
}

impl ShellTaskView {
    /// A finished command read to its last byte.
    pub(super) fn read_to_end(&self) -> bool {
        !self.has_more && !matches!(self.status, "queued" | "running")
    }
}

impl ShellTasks {
    /// Removes a task that failed before its worker was spawned.
    pub(super) fn discard_unstarted(&self, id: &str) {
        let Ok(mut tasks) = self.tasks.lock() else {
            return;
        };
        let Some(task) = tasks.get(id) else { return };
        let unstarted = task.join.try_lock().is_ok()
            && task
                .state
                .lock()
                .is_ok_and(|state| state.status == "queued");
        if unstarted {
            task.cancellation.cancel();
            tasks.remove(id);
        }
    }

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
        project: Option<ProjectId>,
        (owner_project, owner): crate::SeatKey,
        (run, call): (RunId, ToolCallId),
        output: std::fs::File,
        command: &str,
        wake: bool,
        mut redactions: Vec<String>,
    ) -> Result<ShellTaskHandle, ()> {
        let mut tasks = self.tasks.lock().map_err(|_| ())?;
        if tasks.len() >= MAX_REGISTERED_TASKS {
            // Never evict a pending wake or a command still owned by a foreground call.
            let oldest = tasks
                .iter()
                .filter_map(|(id, task)| {
                    let state = task.state.lock().ok()?;
                    (state.wake && state.announced && state.run_over && state.saving.is_none())
                        .then_some((state.retained_since?, id))
                })
                .min_by_key(|(at, _)| *at)
                .ok_or(())?
                .1
                .clone();
            tasks.remove(&oldest);
        }
        redactions.sort_by_key(|value| std::cmp::Reverse(value.len()));
        let id = hull_core::CommandId::new().to_string();
        let task = Arc::new(ShellTask {
            owner_project,
            project,
            owner,
            run,
            call,
            command: redact_text(command, &redactions)
                .chars()
                .take(200)
                .collect(),
            started: std::time::Instant::now(),
            cancellation: CancellationToken::new(),
            state: Mutex::new(ShellTaskState {
                wake,
                moved: false,
                run_over: false,
                announced: false,
                retrying: false,
                saving: None,
                status: "queued",
                exit_code: None,
                detail: None,
                cleanup_complete: None,
                output,
                output_failed: false,
                pending_output: HashMap::new(),
                redaction_pending: HashMap::new(),
                redactions: redactions
                    .into_iter()
                    .filter(|value| !value.is_empty())
                    .map(String::into_bytes)
                    .collect(),
                next_offset: 0,
                last_stream: "stdout".to_owned(),
                at_line_start: true,
                active_permit: None,
                retained_since: None,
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

    /// Turns a running foreground command into a waking one. Returns false once it has finished
    /// or is being stopped, so its result still belongs to the waiting call.
    pub(super) fn move_to_background(&self, id: &str) -> bool {
        let Some(task) = self
            .tasks
            .lock()
            .ok()
            .and_then(|tasks| tasks.get(id).cloned())
        else {
            return false;
        };
        let Ok(mut state) = task.state.lock() else {
            return false;
        };
        if state.retained_since.is_some() || task.cancellation.is_cancelled() {
            return false;
        }
        state.wake = true;
        state.moved = true;
        true
    }

    /// Records the outcome and returns whether the seat should be woken for it.
    pub(super) fn finish(&self, id: &str, completion: ShellTaskCompletion) -> bool {
        let Ok(mut tasks) = self.tasks.lock() else {
            return false;
        };
        // A finished waking task stays readable after its run ends, for a while.
        tasks.retain(|_, task| {
            task.state.lock().map_or(true, |state| {
                !state.wake
                    || !state.announced
                    || state
                        .retained_since
                        .is_none_or(|at| at.elapsed() < WAKE_TASK_RETENTION)
            })
        });
        let Some(task) = tasks.get(id) else {
            return false;
        };
        let Ok(mut state) = task.state.lock() else {
            return false;
        };
        flush_pending_output(&mut state);
        flush_redaction_pending(&mut state);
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
        state.retained_since = Some(std::time::Instant::now());
        // Stopping the command wakes nobody.
        state.announced |= state.status == "cancelled";
        let wakes = state.wake && !state.announced;
        let active_permit = state.active_permit.take();
        drop(state);
        drop(active_permit);
        wakes
    }

    pub(super) fn read(
        &self,
        id: &str,
        project: Option<ProjectId>,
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
            command: task.command.clone(),
            output_bytes: state.next_offset,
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

    /// A command's own result: its whole output, or the start and end of output longer than one
    /// read, with `next_offset` at the start of what was left out.
    pub(super) fn read_result(
        &self,
        id: &str,
        project: Option<ProjectId>,
        owner: SeatId,
        run: RunId,
    ) -> Result<ShellTaskView, ShellTaskAccessError> {
        let mut view = self.read(id, project, owner, run, 0, MAX_READ_BYTES)?;
        if view.output_bytes <= MAX_READ_BYTES as u64 {
            return Ok(view);
        }
        let head = self.read(id, project, owner, run, 0, RESULT_HEAD_BYTES)?;
        let tail_start = view.output_bytes - RESULT_TAIL_BYTES as u64;
        let tail = self.read(id, project, owner, run, tail_start, RESULT_TAIL_BYTES)?;
        view.output = format!(
            "{}\n[... {} bytes left out; read them with action read and after_offset {} ...]\n{}",
            head.output,
            tail_start - head.next_offset,
            head.next_offset,
            tail.output,
        );
        view.next_offset = head.next_offset;
        view.has_more = true;
        view.gap = true;
        Ok(view)
    }

    /// The tail of the output a run's `shell` call has retained so far. Reads the output file.
    pub(super) fn live_output(&self, run: RunId, call: ToolCallId) -> Option<LiveShellOutput> {
        let task = self
            .tasks
            .lock()
            .ok()?
            .values()
            .find(|task| task.run == run && task.call == call)
            .cloned()?;
        let state = task.state.lock().ok()?;
        let (output, truncated) = output_tail(&state)?;
        drop(state);
        Some(LiveShellOutput {
            elapsed: task.started.elapsed(),
            output,
            truncated,
        })
    }

    pub(super) async fn cancel(
        self: &Arc<Self>,
        id: &str,
        project: Option<ProjectId>,
        owner: SeatId,
        run: RunId,
    ) -> Result<ShellTaskView, ShellTaskAccessError> {
        let task = self.lookup(id, project, owner, run)?;
        task.suppress_wake();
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
        tokio::task::spawn_blocking(move || manager.read_result(&id, project, owner, run))
            .await
            .map_err(|_| ShellTaskAccessError::Unavailable)?
    }

    /// The run that started a command has read its finished output to the end, so nothing needs
    /// to wake the seat for it. A later run that reads it leaves the wake, which still owes the
    /// request the command's run was serving its answer.
    pub(super) fn result_read(&self, id: &str, run: RunId) {
        let Ok(tasks) = self.tasks.lock() else { return };
        if let Some(task) = tasks.get(id).filter(|task| task.run == run)
            && let Ok(mut state) = task.state.lock()
        {
            state.announced = true;
            if let Some(claim) = state.saving.take() {
                claim.cancel();
            }
        }
    }

    /// Whether `run` started a waking command that is still running, or has finished without
    /// the seat hearing of it, so the turn that reads the result still owes the answer.
    pub(super) fn waiting_for(&self, run: RunId) -> bool {
        let Ok(tasks) = self.tasks.lock() else {
            return false;
        };
        tasks
            .values()
            .filter(|task| task.run == run)
            .any(|task| task.state.lock().is_ok_and(|state| state.outstanding()))
    }

    /// Whether a command of this seat will still wake it.
    pub(super) fn seat_waiting(&self, seat: SeatId) -> bool {
        !self.outstanding_tasks(|_, owner| owner == seat).is_empty()
    }

    /// The waking commands of these seats still running or still owed to their seat.
    fn outstanding_tasks(
        &self,
        matches: impl Fn(Option<ProjectId>, SeatId) -> bool,
    ) -> Vec<Arc<ShellTask>> {
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .filter(|task| {
                matches(task.owner_project, task.owner)
                    && task
                        .state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .outstanding()
            })
            .cloned()
            .collect()
    }

    pub(super) fn outstanding_seats(&self) -> impl Iterator<Item = crate::SeatKey> {
        self.outstanding_tasks(|_, _| true)
            .into_iter()
            .map(|task| (task.owner_project, task.owner))
    }

    pub(super) fn outstanding_run(
        &self,
        matches: impl Fn(Option<ProjectId>, SeatId) -> bool,
    ) -> Option<RunId> {
        self.outstanding_tasks(matches).first().map(|task| task.run)
    }

    /// Release a failed claim for retry. Only a committed message settles the wake.
    pub(super) fn finish_delivery(&self, id: &str, saved: bool) {
        let Ok(tasks) = self.tasks.lock() else { return };
        if let Some(task) = tasks.get(id)
            && let Ok(mut state) = task.state.lock()
        {
            if saved {
                // Give the queued message a full retention window even after a long wait.
                state.announced = true;
                state.retained_since = Some(std::time::Instant::now());
            }
            if let Some(done) = state.saving.take() {
                done.cancel();
            }
        }
    }

    /// A store write owns a completion claim until it reports success or failure. Shutdown must
    /// not mistake such a write for an already durable wake: stealing it can race the writer and
    /// produce a duplicate wake, while dropping it loses the retained result.
    pub(super) fn has_delivery_claims(&self) -> bool {
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .any(|task| {
                task.state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .saving
                    .is_some()
            })
    }

    /// Takes retry ownership of these failed saves and returns the ones no retry chain owns yet.
    pub(super) fn own_retries(&self, ids: Vec<String>) -> Vec<String> {
        let tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        ids.into_iter()
            .filter(|id| {
                tasks.get(id).is_some_and(|task| {
                    let mut state = task.state.lock().unwrap_or_else(PoisonError::into_inner);
                    !std::mem::replace(&mut state.retrying, true)
                })
            })
            .collect()
    }

    /// Ends a retry chain's ownership of these completions.
    pub(super) fn release_retries(&self, ids: &[String]) {
        let tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        for task in ids.iter().filter_map(|id| tasks.get(id)) {
            task.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retrying = false;
        }
    }

    /// Records that a run ended and returns whether it left waking commands that may still have
    /// a saved result to deliver. A stopped run's waking commands never announce themselves.
    pub(super) fn run_ended(&self, run: RunId, stopped: bool) -> bool {
        let Ok(tasks) = self.tasks.lock() else {
            return false;
        };
        let mut wakes = false;
        for task in tasks.values().filter(|task| task.run == run) {
            if let Ok(mut state) = task.state.lock() {
                state.run_over = true;
                state.announced |= stopped;
                wakes |= state.wake && !stopped;
            }
        }
        wakes
    }

    /// Finished waking commands, one claim at a time. Persistence happens when the worker exits;
    /// the store separately defers dispatch until its source run has ended.
    /// Claims only the retained completions owned by one retry chain when IDs are supplied.
    pub(super) fn take_completions_for(
        &self,
        owner: SeatId,
        only: Option<&[String]>,
    ) -> Vec<ShellCompletion> {
        let Ok(tasks) = self.tasks.lock() else {
            return Vec::new();
        };
        let mut found: Vec<_> = tasks
            .iter()
            .filter(|(_, task)| task.owner == owner)
            .filter(|(id, _)| only.is_none_or(|ids| ids.contains(id)))
            .filter_map(|(id, task)| {
                let mut state = task.state.lock().ok()?;
                if !state.wake
                    || state.announced
                    || state.saving.is_some()
                    || state.retained_since.is_none()
                {
                    return None;
                }
                state.saving = Some(CancellationToken::new());
                let (output, output_truncated, output_unavailable) = completion_output(&state);
                Some((
                    state.retained_since,
                    ShellCompletion {
                        id: id.clone(),
                        run: task.run,
                        call: task.call,
                        command: task.command.clone(),
                        status: state.status,
                        exit_code: state.exit_code,
                        output_bytes: state.next_offset,
                        output,
                        output_truncated,
                        output_unavailable,
                        detail: state.detail.clone(),
                    },
                ))
            })
            .collect();
        found.sort_by_key(|(finished, _)| *finished);
        found
            .into_iter()
            .map(|(_, completion)| completion)
            .collect()
    }

    /// Stops the commands that end with their run: all but waking ones, and when the run was
    /// stopped, also those it was waiting for when a message moved them to the background.
    pub(super) async fn finish_run(&self, run: RunId, stopped: bool) {
        let (ids, tasks): (Vec<_>, Vec<_>) = self
            .tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, task)| {
                let state = task.state.lock().unwrap_or_else(PoisonError::into_inner);
                task.run == run && (!state.wake || (stopped && state.moved))
            })
            .map(|(id, task)| (id.clone(), task.clone()))
            .unzip();
        tasks.iter().for_each(|task| task.suppress_wake());
        Self::cancel_and_join(tasks, "run cleanup").await;
        let mut registered = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        for id in ids {
            registered.remove(&id);
        }
    }

    /// Suppress and stop the waking commands for these seats before their messages are drained.
    pub(super) async fn stop_wakes(&self, matches: impl Fn(Option<ProjectId>, SeatId) -> bool) {
        let tasks = self.outstanding_tasks(matches);
        tasks.iter().for_each(|task| task.suppress_wake());
        Self::cancel_and_join(tasks, "stop").await;
    }

    /// Shutdown owns every shell worker, including retained completed commands.
    pub(super) async fn shutdown(&self) {
        let tasks = self
            .tasks
            .lock()
            .map(|tasks| tasks.values().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        // A worker can record a completion while shutdown joins it; the final flush saves it.
        Self::cancel_and_join(tasks, "shutdown").await;
    }

    async fn cancel_and_join(tasks: Vec<Arc<ShellTask>>, operation: &'static str) {
        for task in &tasks {
            task.cancellation.cancel();
        }
        for task in tasks {
            // A retry can be saving on another worker. Drain messages only after that write.
            let saving = task
                .state
                .lock()
                .ok()
                .and_then(|state| state.saving.clone());
            if let Some(done) = saving {
                done.cancelled().await;
            }
            let mut join = task.join.lock().await;
            if let Some(join) = join.take()
                && let Err(error) = join.await
            {
                tracing::warn!(
                    cancelled = error.is_cancelled(),
                    %operation,
                    "shell task join failed"
                );
            }
        }
    }

    fn lookup(
        &self,
        id: &str,
        project: Option<ProjectId>,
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
        let wakes = task.state.lock().is_ok_and(|state| state.wake);
        if task.project != project || task.owner != owner || (task.run != run && !wakes) {
            return Err(ShellTaskAccessError::Denied);
        }
        Ok(task)
    }
}

/// The last page of retained output and whether earlier output was left out. Output has
/// already passed through the task's streaming redactor before it reaches this file.
fn output_tail(state: &ShellTaskState) -> Option<(String, bool)> {
    if state.output_failed {
        return None;
    }
    let start = state.next_offset.saturating_sub(MAX_READ_BYTES as u64);
    let mut tail = vec![0; usize::try_from(state.next_offset - start).ok()?];
    state.output.read_exact_at(&mut tail, start).ok()?;
    // The page may begin inside a character; drop its continuation bytes.
    let first = tail
        .iter()
        .position(|byte| byte & 0xC0 != 0x80)
        .unwrap_or(tail.len());
    let tail = &tail[first..];
    // A bounded read can begin inside a line, including inside a credential. Show only
    // complete lines rather than handing a partial token to the display redactor.
    let tail = if start > 0 {
        tail.iter()
            .position(|byte| *byte == b'\n')
            .map_or(&[][..], |newline| &tail[newline + 1..])
    } else {
        tail
    };
    Some((String::from_utf8_lossy(tail).into_owned(), start > 0))
}

/// The final page a wake reports: the output's tail, where errors and summaries end up.
fn completion_output(state: &ShellTaskState) -> (String, bool, bool) {
    output_tail(state).map_or((String::new(), false, true), |(output, truncated)| {
        (output, truncated, false)
    })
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
        redact_and_append_output_bytes(&mut state, stream, &complete, false);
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
    // Stdout is the unlabelled default so JSON and URLs stay intact across reads;
    // a label marks each switch of stream, starting on a fresh line.
    let mut chunk = Vec::with_capacity(bytes.len() + stream.len() + 4);
    if state.last_stream != stream {
        if !state.at_line_start {
            chunk.push(b'\n');
        }
        chunk.extend_from_slice(format!("[{stream}] ").as_bytes());
        state.last_stream = stream.to_owned();
    }
    chunk.extend_from_slice(bytes);
    if state
        .output
        .write_all_at(&chunk, state.next_offset)
        .is_err()
    {
        state.output_failed = true;
        return;
    }
    state.next_offset = state.next_offset.saturating_add(chunk.len() as u64);
    state.at_line_start = bytes.ends_with(b"\n");
}

pub(crate) fn redact_text(text: &str, redactions: &[String]) -> String {
    redactions
        .iter()
        .filter(|value| !value.is_empty())
        .fold(text.to_owned(), |text, value| {
            text.replace(value, "[redacted]")
        })
}

fn redact_and_append_output_bytes(
    state: &mut ShellTaskState,
    stream: &str,
    bytes: &[u8],
    flush: bool,
) {
    if state.redactions.is_empty() {
        append_output_bytes(state, stream, bytes);
        return;
    }
    let pending = state
        .redaction_pending
        .entry(stream.to_owned())
        .or_default();
    pending.extend_from_slice(bytes);
    let input = std::mem::take(pending);
    let mut output = Vec::with_capacity(input.len());
    let mut offset = 0;
    while offset < input.len() {
        let remainder = &input[offset..];
        if !flush
            && state
                .redactions
                .iter()
                .any(|secret| secret.len() > remainder.len() && secret.starts_with(remainder))
        {
            break;
        } else if let Some(secret) = state
            .redactions
            .iter()
            .filter(|secret| remainder.starts_with(secret.as_slice()))
            .max_by_key(|secret| secret.len())
        {
            output.extend_from_slice(b"[redacted]");
            offset += secret.len();
        } else {
            output.push(input[offset]);
            offset += 1;
        }
    }
    *pending = input[offset..].to_vec();
    append_output_bytes(state, stream, &output);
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

fn flush_redaction_pending(state: &mut ShellTaskState) {
    let pending = std::mem::take(&mut state.redaction_pending);
    for (stream, bytes) in pending {
        redact_and_append_output_bytes(state, &stream, &bytes, true);
    }
    state.redactions.clear();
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
    // `next_utf8_unit_end` deliberately always advances: readers use it to make progress over
    // malformed bytes. Only a final-page boundary may discard an incomplete suffix.
    if let Err(error) = std::str::from_utf8(&bytes[..target])
        && error.error_len().is_none()
    {
        return error.valid_up_to();
    }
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
