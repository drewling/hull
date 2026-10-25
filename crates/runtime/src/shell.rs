use hull_core::{OwnerFence, ProjectId, RunId};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::{sync::Mutex as AsyncMutex, task::JoinHandle};
use tokio_util::sync::CancellationToken;

const MAX_TASKS: usize = 128;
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
    base_offset: u64,
    next_offset: u64,
}

struct ShellTask {
    project: ProjectId,
    owner: OwnerFence,
    run: RunId,
    cancellation: CancellationToken,
    state: Mutex<ShellTaskState>,
    join: AsyncMutex<Option<JoinHandle<()>>>,
}

#[derive(Default)]
pub(super) struct ShellTasks {
    tasks: Mutex<HashMap<String, Arc<ShellTask>>>,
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
    pub(super) fn start(
        &self,
        project: ProjectId,
        owner: OwnerFence,
        run: RunId,
    ) -> Result<ShellTaskHandle, ()> {
        let mut tasks = self.tasks.lock().map_err(|_| ())?;
        if tasks.len() >= MAX_TASKS {
            return Err(());
        }
        let id = hull_core::CommandId::new().to_string();
        let task = Arc::new(ShellTask {
            project,
            owner,
            run,
            cancellation: CancellationToken::new(),
            state: Mutex::new(ShellTaskState {
                status: "running",
                exit_code: None,
                detail: None,
                cleanup_complete: None,
                output: VecDeque::new(),
                base_offset: 0,
                next_offset: 0,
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

    pub(super) fn finish(&self, id: &str, completion: ShellTaskCompletion) {
        let Ok(tasks) = self.tasks.lock() else {
            return;
        };
        let Some(task) = tasks.get(id) else {
            return;
        };
        if let Ok(mut state) = task.state.lock() {
            state.status = completion.status;
            state.exit_code = completion.exit_code;
            state.detail = completion.detail;
            state.cleanup_complete = completion.cleanup_complete;
        }
    }

    pub(super) fn read(
        &self,
        id: &str,
        project: ProjectId,
        owner: OwnerFence,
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
        let start = after_offset.max(state.base_offset).min(state.next_offset);
        let start_index = usize::try_from(start - state.base_offset)
            .map_err(|_| ShellTaskAccessError::Unavailable)?;
        let bytes = state
            .output
            .iter()
            .skip(start_index)
            .take(max_bytes.min(MAX_READ_BYTES))
            .copied()
            .collect::<Vec<_>>();
        Ok(ShellTaskView {
            id: id.to_owned(),
            status: state.status,
            exit_code: state.exit_code,
            detail: state.detail.clone(),
            cleanup_complete: state.cleanup_complete,
            output: String::from_utf8_lossy(&bytes).into_owned(),
            next_offset: start.saturating_add(bytes.len() as u64),
            gap,
        })
    }

    pub(super) async fn cancel(
        &self,
        id: &str,
        project: ProjectId,
        owner: OwnerFence,
        run: RunId,
    ) -> Result<ShellTaskView, ShellTaskAccessError> {
        let task = self.lookup(id, project, owner, run)?;
        task.cancellation.cancel();
        let mut join = task.join.lock().await;
        if let Some(join) = join.take() {
            let _ = join.await;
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
                let _ = join.await;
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
                let _ = join.await;
            }
        }
    }

    fn lookup(
        &self,
        id: &str,
        project: ProjectId,
        owner: OwnerFence,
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
        let Ok(mut state) = self.task.state.lock() else {
            return;
        };
        let mut chunk = format!("[{stream}] ").into_bytes();
        chunk.extend_from_slice(bytes);
        for byte in chunk {
            state.output.push_back(byte);
            state.next_offset = state.next_offset.saturating_add(1);
            if state.output.len() > MAX_RETAINED_OUTPUT_BYTES {
                state.output.pop_front();
                state.base_offset = state.base_offset.saturating_add(1);
            }
        }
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
pub(super) enum ShellTaskAccessError {
    Missing,
    Denied,
    Unavailable,
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{Generation, OwnerFence, RunId, SeatId};

    fn owner() -> OwnerFence {
        OwnerFence::new(SeatId::new(), Generation::FIRST)
    }

    #[test]
    fn task_reads_are_bounded_and_handles_are_fenced_to_their_run() {
        let tasks = ShellTasks::default();
        let project = ProjectId::new();
        let owner = owner();
        let run = RunId::new();
        let handle = tasks.start(project, owner, run).unwrap();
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
    fn task_handles_are_fenced_to_their_project_and_owner() {
        let tasks = ShellTasks::default();
        let project = ProjectId::new();
        let owner = owner();
        let run = RunId::new();
        let handle = tasks.start(project, owner, run).unwrap();

        assert!(matches!(
            tasks.read(&handle.id, ProjectId::new(), owner, run, 0, MAX_READ_BYTES),
            Err(ShellTaskAccessError::Denied)
        ));
        assert!(matches!(
            tasks.read(
                &handle.id,
                project,
                OwnerFence::new(owner.seat, owner.generation.next().unwrap()),
                run,
                0,
                MAX_READ_BYTES
            ),
            Err(ShellTaskAccessError::Denied)
        ));
    }

    #[tokio::test]
    async fn finishing_a_run_cancels_and_removes_its_background_handles() {
        let tasks = ShellTasks::default();
        let project = ProjectId::new();
        let owner = owner();
        let run = RunId::new();
        let handle = tasks.start(project, owner, run).unwrap();

        tasks.finish_run(run).await;

        assert!(handle.cancellation.is_cancelled());
        assert!(matches!(
            tasks.read(&handle.id, project, owner, run, 0, MAX_READ_BYTES),
            Err(ShellTaskAccessError::Missing)
        ));
    }
}
