use hull_core::{ProjectId, RunId, SeatId, ToolCallId};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::FileExt;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError, atomic::AtomicBool},
};
use tokio::{sync::Mutex as AsyncMutex, task::JoinHandle};
use tokio_util::sync::CancellationToken;

pub(super) const MAX_READ_BYTES: usize = 64 * 1024;
/// What a command's result keeps of output longer than one read. Errors end up last.
const RESULT_HEAD_BYTES: usize = 8 * 1024;
const RESULT_TAIL_BYTES: usize = 24 * 1024;
// Each registered command holds an open output file, even when delivery fails.
const MAX_REGISTERED_TASKS: usize = 1024;
const WAKE_TASK_RETENTION: std::time::Duration = std::time::Duration::from_secs(60 * 60);

#[cfg(unix)]
fn read_exact_at(file: &std::fs::File, bytes: &mut [u8], offset: u64) -> std::io::Result<()> {
    file.read_exact_at(bytes, offset)
}

#[cfg(windows)]
fn read_exact_at(
    file: &std::fs::File,
    mut bytes: &mut [u8],
    mut offset: u64,
) -> std::io::Result<()> {
    while !bytes.is_empty() {
        let count = file.seek_read(bytes, offset)?;
        if count == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        offset += count as u64;
        bytes = &mut bytes[count..];
    }
    Ok(())
}

#[cfg(unix)]
fn write_all_at(file: &std::fs::File, bytes: &[u8], offset: u64) -> std::io::Result<()> {
    file.write_all_at(bytes, offset)
}

#[cfg(windows)]
fn write_all_at(file: &std::fs::File, mut bytes: &[u8], mut offset: u64) -> std::io::Result<()> {
    while !bytes.is_empty() {
        let count = file.seek_write(bytes, offset)?;
        if count == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        offset += count as u64;
        bytes = &bytes[count..];
    }
    Ok(())
}

#[derive(Clone)]
pub(super) struct ShellTaskOutput {
    task: Arc<ShellTask>,
}

pub(super) struct ShellTaskCompletion {
    pub status: &'static str,
    pub exit_code: Option<i32>,
    pub detail: Option<String>,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CommandMode {
    /// The turn waits for it, so it ends with the turn.
    Foreground,
    /// Keeps running until it exits or is stopped. Nothing waits for it.
    Background,
    /// Runs in the background and wakes its seat once when it finishes.
    Waking,
}

struct ShellTaskState {
    mode: CommandMode,
    /// The originating run has ended, so its seat may be told about this command.
    run_over: bool,
    /// The seat was stopped, or was already told, so nothing more announces this command.
    announced: bool,
    /// Its message is being saved, so the request it serves is still owed an answer. Cancelled
    /// once that save settles, saved or not.
    saving: Option<CancellationToken>,
    status: &'static str,
    exit_code: Option<i32>,
    detail: Option<String>,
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
    /// Set when the command finishes and reset once its completion message is saved; retention
    /// counts from here.
    retained_since: Option<std::time::Instant>,
    /// Another request still waits for this command, so stopping it is reported too.
    report_stop: bool,
}

impl ShellTaskState {
    /// Its seat is still owed the result.
    fn outstanding(&self) -> bool {
        self.mode == CommandMode::Waking
            && (self.retained_since.is_none() || !self.announced || self.saving.is_some())
    }

    /// Still running after its turn, or owed to its seat: there is something left to stop.
    fn live(&self) -> bool {
        self.outstanding()
            || (self.mode != CommandMode::Foreground && self.retained_since.is_none())
    }

    /// Nothing announces this command any more. It keeps running unless also cancelled.
    fn drop_wake(&mut self) {
        self.announced = true;
        if self.mode == CommandMode::Waking {
            self.mode = CommandMode::Background;
        }
    }
}

struct ShellTask {
    id: String,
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
            state.drop_wake();
        }
    }

    /// Waits for a completion save in progress, if any.
    async fn saved(&self) {
        let saving = self
            .state
            .lock()
            .ok()
            .and_then(|state| state.saving.clone());
        if let Some(done) = saving {
            done.cancelled().await;
        }
    }

    /// Waits for a stopped command's worker. One that ended without recording an outcome is
    /// recorded as failed, so nothing waits for it.
    async fn join(&self, operation: &'static str) {
        let mut join = self.join.lock().await;
        let Some(worker) = join.take() else { return };
        if let Err(error) = worker.await {
            tracing::warn!(
                cancelled = error.is_cancelled(),
                %operation,
                "shell task join failed"
            );
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.retained_since.is_none() {
            state.status = "failed";
            state.detail = Some("the command's outcome could not be recorded".into());
            state.retained_since = Some(std::time::Instant::now());
        }
    }
}

#[derive(Default)]
pub(super) struct ShellTasks {
    tasks: Mutex<HashMap<String, Arc<ShellTask>>>,
    /// A completion save failed while Hull was quitting. No writer tries again until the next
    /// quit, which would otherwise wait out the locked database once for each of them.
    pub(super) quit_save_failed: AtomicBool,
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
        !self.has_more && self.status != "running"
    }
}

impl ShellTasks {
    /// Removes a task that failed before its worker was spawned.
    pub(super) fn discard(&self, id: &str) {
        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.remove(id);
        }
    }

    pub(super) fn start(
        &self,
        project: Option<ProjectId>,
        (owner_project, owner): crate::SeatKey,
        (run, call): (RunId, ToolCallId),
        output: std::fs::File,
        command: &str,
        mode: CommandMode,
        mut redactions: Vec<String>,
    ) -> Result<ShellTaskHandle, ()> {
        let mut tasks = self.tasks.lock().map_err(|_| ())?;
        if tasks.len() >= MAX_REGISTERED_TASKS {
            // Never evict a pending wake or a command still owned by a foreground call.
            let oldest = tasks
                .iter()
                .filter_map(|(id, task)| {
                    let state = task.state.lock().ok()?;
                    (state.mode != CommandMode::Foreground
                        && !state.outstanding()
                        && state.run_over)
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
            id: id.clone(),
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
                mode,
                run_over: false,
                announced: false,
                saving: None,
                status: "running",
                exit_code: None,
                detail: None,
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
                retained_since: None,
                report_stop: false,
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
        state.mode = CommandMode::Waking;
        true
    }

    /// Records the outcome and returns whether the seat should be woken for it.
    pub(super) fn finish(&self, id: &str, completion: ShellTaskCompletion) -> bool {
        let Ok(mut tasks) = self.tasks.lock() else {
            return false;
        };
        // A finished background command stays readable after its run ends, for a while.
        tasks.retain(|_, task| {
            task.state.lock().map_or(true, |state| {
                state.mode == CommandMode::Foreground
                    || state.outstanding()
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
        state.retained_since = Some(std::time::Instant::now());
        // Stopping the command wakes nobody, unless someone else still waits for it.
        state.announced |= state.status == "cancelled" && !state.report_stop;
        state.mode == CommandMode::Waking && !state.announced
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
        read_exact_at(&state.output, &mut retained, buffer_start)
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

    /// Stops a command. Its wake stays when `keep_wake`, to report the stopped command.
    pub(super) async fn cancel(
        self: &Arc<Self>,
        id: &str,
        project: Option<ProjectId>,
        owner: SeatId,
        run: RunId,
        keep_wake: bool,
    ) -> Result<ShellTaskView, ShellTaskAccessError> {
        let task = self.lookup(id, project, owner, run)?;
        if !keep_wake {
            task.suppress_wake();
        } else if let Ok(mut state) = task.state.lock() {
            state.report_stop = true;
        }
        task.cancellation.cancel();
        task.join("cancellation").await;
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

    /// Commands an earlier turn of this seat left running that will wake it when they exit.
    pub(super) fn waking_commands_before(&self, seat: SeatId, run: RunId) -> Vec<String> {
        self.filter_tasks(
            |_, owner| owner == seat,
            |state| state.outstanding() && state.status == "running",
        )
        .into_iter()
        .filter(|task| task.run != run)
        .map(|task| task.command.clone())
        .collect()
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
        self.filter_tasks(matches, ShellTaskState::outstanding)
    }

    /// The commands of these seats that can still be stopped, waking or not.
    fn live_tasks(
        &self,
        matches: impl Fn(Option<ProjectId>, SeatId) -> bool,
    ) -> Vec<Arc<ShellTask>> {
        self.filter_tasks(matches, ShellTaskState::live)
    }

    fn filter_tasks(
        &self,
        matches: impl Fn(Option<ProjectId>, SeatId) -> bool,
        wanted: fn(&ShellTaskState) -> bool,
    ) -> Vec<Arc<ShellTask>> {
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .filter(|task| {
                matches(task.owner_project, task.owner)
                    && wanted(&task.state.lock().unwrap_or_else(PoisonError::into_inner))
            })
            .cloned()
            .collect()
    }

    pub(super) fn outstanding_seats(&self) -> impl Iterator<Item = crate::SeatKey> {
        self.outstanding_tasks(|_, _| true)
            .into_iter()
            .map(|task| (task.owner_project, task.owner))
    }

    /// Whether any command still owes its seat a result.
    pub(super) fn owes_results(&self) -> bool {
        !self.outstanding_tasks(|_, _| true).is_empty()
    }

    /// The run that started a command of these seats that can still be stopped.
    pub(super) fn live_run(
        &self,
        matches: impl Fn(Option<ProjectId>, SeatId) -> bool,
    ) -> Option<RunId> {
        self.live_tasks(matches).first().map(|task| task.run)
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
                if stopped {
                    state.drop_wake();
                }
                wakes |= state.mode == CommandMode::Waking;
            }
        }
        wakes
    }

    /// Finished waking commands, one claim at a time. Persistence happens when the worker exits;
    /// the store separately defers dispatch until its source run has ended.
    pub(super) fn take_completions_for(&self, owner: SeatId) -> Vec<ShellCompletion> {
        let Ok(tasks) = self.tasks.lock() else {
            return Vec::new();
        };
        let mut found: Vec<_> = tasks
            .iter()
            .filter(|(_, task)| task.owner == owner)
            .filter_map(|(id, task)| {
                let mut state = task.state.lock().ok()?;
                if state.mode != CommandMode::Waking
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

    /// Stops the commands that end with their run: those it was still waiting for.
    pub(super) async fn finish_run(&self, run: RunId) {
        let (ids, tasks): (Vec<_>, Vec<_>) = self
            .tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, task)| {
                let state = task.state.lock().unwrap_or_else(PoisonError::into_inner);
                task.run == run && state.mode == CommandMode::Foreground
            })
            .map(|(id, task)| (id.clone(), task.clone()))
            .unzip();
        Self::cancel_and_join(tasks, "run cleanup").await;
        let mut registered = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        for id in ids {
            registered.remove(&id);
        }
    }

    /// Keeps these seats' commands running without waking anyone, once any result being saved
    /// has landed, so their messages can then be drained.
    pub(super) async fn silence(
        &self,
        matches: impl Fn(Option<ProjectId>, SeatId) -> bool,
    ) -> std::collections::BTreeSet<SeatId> {
        let tasks = self.outstanding_tasks(matches);
        let owners = tasks.iter().map(|task| task.owner).collect();
        for task in tasks {
            task.suppress_wake();
            task.saved().await;
        }
        owners
    }

    /// Stops these seats' background commands before their messages are drained, and returns
    /// their ids and owners.
    pub(super) async fn stop_scope(
        &self,
        matches: impl Fn(Option<ProjectId>, SeatId) -> bool,
    ) -> Vec<(String, SeatId)> {
        let tasks = self.live_tasks(matches);
        tasks.iter().for_each(|task| task.suppress_wake());
        let ids = tasks
            .iter()
            .map(|task| (task.id.clone(), task.owner))
            .collect();
        Self::cancel_and_join(tasks, "stop").await;
        ids
    }

    /// The commands a run started that are still running after it.
    pub(super) fn running_from(&self, run: RunId) -> Vec<String> {
        self.live_tasks(|_, _| true)
            .into_iter()
            .filter(|task| {
                task.run == run
                    && task
                        .state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .retained_since
                        .is_none()
            })
            .map(|task| task.id.clone())
            .collect()
    }

    /// This project's outstanding waking commands and the runs that started them, without those
    /// already stopped for good, so a caller that repeats until none are left always ends.
    pub(super) fn unstopped_commands(&self, project: ProjectId) -> Vec<(String, RunId)> {
        self.outstanding_tasks(|owner, _| owner == Some(project))
            .into_iter()
            .filter(|task| {
                let state = task.state.lock().unwrap_or_else(PoisonError::into_inner);
                !(state.announced && task.cancellation.is_cancelled())
            })
            .map(|task| (task.id.clone(), task.run))
            .collect()
    }

    /// Suppress and stop these waking commands.
    pub(super) async fn stop_commands(&self, ids: &[String]) {
        let mut tasks = self.outstanding_tasks(|_, _| true);
        tasks.retain(|task| ids.contains(&task.id));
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
            // Another worker can be saving it. Drain messages only after that write.
            task.saved().await;
            task.join(operation).await;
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
        let background = task
            .state
            .lock()
            .is_ok_and(|state| state.mode != CommandMode::Foreground);
        if task.project != project || task.owner != owner || (task.run != run && !background) {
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
    read_exact_at(&state.output, &mut tail, start).ok()?;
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
    if write_all_at(&state.output, &chunk, state.next_offset).is_err() {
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
