use std::{
    future::Future,
    sync::{Arc, Mutex},
};
use tokio::{
    runtime::Handle,
    sync::Notify,
    task::{JoinError, JoinHandle},
};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

pub const MAX_ACTIVE_READS: usize = 4;

#[derive(Debug)]
pub enum ReadExecutionError {
    Busy,
    Closed,
    TaskFailed(JoinError),
}

struct Reads {
    accepting: bool,
    active: usize,
    foreground: usize,
    cancellable: Vec<CancellationToken>,
}

pub enum ReadAdmission {
    Acquired(ReadGuard),
    Busy,
    Closed,
}

/// Tracks host executor work up to the App's earlier shutdown boundary.
pub struct ReadTracker {
    reads: Mutex<Reads>,
    changed: Notify,
}

impl Default for ReadTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ReadTracker {
    pub fn new() -> Self {
        Self {
            reads: Mutex::new(Reads {
                accepting: true,
                active: 0,
                foreground: 0,
                cancellable: Vec::new(),
            }),
            changed: Notify::new(),
        }
    }

    pub fn begin(self: &Arc<Self>) -> ReadAdmission {
        let mut reads = self
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !reads.accepting {
            return ReadAdmission::Closed;
        }
        if reads.foreground >= MAX_ACTIVE_READS {
            return ReadAdmission::Busy;
        }
        reads.active += 1;
        reads.foreground += 1;
        ReadAdmission::Acquired(ReadGuard {
            tracker: self.clone(),
            foreground: true,
            cancellation: None,
        })
    }

    pub async fn begin_when_available(self: &Arc<Self>) -> Option<ReadGuard> {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();

            match self.begin() {
                ReadAdmission::Acquired(guard) => return Some(guard),
                ReadAdmission::Closed => return None,
                ReadAdmission::Busy => changed.await,
            }
        }
    }

    pub fn is_accepting(&self) -> bool {
        self.reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .accepting
    }

    pub fn begin_operation(self: &Arc<Self>) -> Option<ReadGuard> {
        let mut reads = self
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !reads.accepting {
            return None;
        }
        reads.active += 1;
        Some(ReadGuard {
            tracker: self.clone(),
            foreground: false,
            cancellation: None,
        })
    }

    pub fn begin_cancellable_operation(
        self: &Arc<Self>,
        cancellation: CancellationToken,
    ) -> Option<ReadGuard> {
        let mut reads = self
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !reads.accepting {
            return None;
        }
        reads.active += 1;
        reads.cancellable.push(cancellation.clone());
        Some(ReadGuard {
            tracker: self.clone(),
            foreground: false,
            cancellation: Some(cancellation),
        })
    }

    /// Waits for a foreground slot and aborts the executor task if the caller drops the read.
    ///
    /// # Errors
    /// Returns Closed if shutdown wins admission, or TaskFailed if the executor task fails.
    pub async fn run_read<F>(
        self: &Arc<Self>,
        executor: &Handle,
        future: F,
    ) -> Result<F::Output, ReadExecutionError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let guard = self
            .begin_when_available()
            .await
            .ok_or(ReadExecutionError::Closed)?;
        run_cancellable(executor, guard, future).await
    }

    /// Waits for a foreground slot. Once admitted, work drains even if the caller drops.
    ///
    /// # Errors
    /// Returns Closed before spawning, or TaskFailed if the executor task fails.
    pub async fn wait_and_drain<F>(
        self: &Arc<Self>,
        executor: &Handle,
        future: F,
    ) -> Result<F::Output, ReadExecutionError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let guard = self
            .begin_when_available()
            .await
            .ok_or(ReadExecutionError::Closed)?;
        spawn_tracked(executor, guard, future)
            .await
            .map_err(ReadExecutionError::TaskFailed)
    }

    /// Runs tracked work without occupying a foreground slot; dropping the caller aborts it.
    ///
    /// # Errors
    /// Returns Closed if shutdown wins admission, or TaskFailed if the executor task fails.
    pub async fn run_operation<F>(
        self: &Arc<Self>,
        executor: &Handle,
        future: F,
    ) -> Result<F::Output, ReadExecutionError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let guard = self.begin_operation().ok_or(ReadExecutionError::Closed)?;
        run_cancellable(executor, guard, future).await
    }

    /// Runs tracked work without taking a foreground slot. Once admitted, it drains even if
    /// the caller drops the result.
    ///
    /// # Errors
    /// Returns Closed before spawning, or TaskFailed if the executor task fails.
    pub async fn drain_operation<F>(
        self: &Arc<Self>,
        executor: &Handle,
        future: F,
    ) -> Result<F::Output, ReadExecutionError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let guard = self.begin_operation().ok_or(ReadExecutionError::Closed)?;
        spawn_tracked(executor, guard, future)
            .await
            .map_err(ReadExecutionError::TaskFailed)
    }

    /// Tries a foreground slot without waiting. Once admitted, work drains even if its caller drops.
    ///
    /// # Errors
    /// Returns Busy or Closed before spawning, or TaskFailed if the executor task fails.
    pub async fn try_read<F>(
        self: &Arc<Self>,
        executor: &Handle,
        future: F,
    ) -> Result<F::Output, ReadExecutionError>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let guard = match self.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Closed => return Err(ReadExecutionError::Closed),
            ReadAdmission::Busy => return Err(ReadExecutionError::Busy),
        };
        spawn_tracked(executor, guard, future)
            .await
            .map_err(ReadExecutionError::TaskFailed)
    }

    pub async fn close_and_drain(&self) {
        let cancellations = {
            let mut reads = self
                .reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            reads.accepting = false;
            reads.cancellable.clone()
        };
        for cancellation in cancellations {
            cancellation.cancel();
        }
        self.changed.notify_waiters();
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let drained = {
                let reads = self
                    .reads
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                reads.active == 0
            };
            if drained {
                return;
            }
            changed.await;
        }
    }
}

async fn run_cancellable<F>(
    executor: &Handle,
    guard: ReadGuard,
    future: F,
) -> Result<F::Output, ReadExecutionError>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    AbortOnDropHandle::new(spawn_tracked(executor, guard, future))
        .await
        .map_err(ReadExecutionError::TaskFailed)
}

fn spawn_tracked<F>(executor: &Handle, guard: ReadGuard, future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    executor.spawn(async move {
        let _guard = guard;
        future.await
    })
}

#[cfg(feature = "test-support")]
pub fn foreground_read_count(tracker: &ReadTracker) -> usize {
    tracker
        .reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .foreground
}

#[cfg(feature = "test-support")]
pub fn has_cancellable_operations(tracker: &ReadTracker) -> bool {
    !tracker
        .reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .cancellable
        .is_empty()
}

pub struct ReadGuard {
    tracker: Arc<ReadTracker>,
    foreground: bool,
    cancellation: Option<CancellationToken>,
}

impl Drop for ReadGuard {
    fn drop(&mut self) {
        let mut reads = self
            .tracker
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cancellation) = &self.cancellation
            && let Some(index) = reads
                .cancellable
                .iter()
                .position(|token| token == cancellation)
        {
            reads.cancellable.swap_remove(index);
        }
        reads.active -= 1;
        if self.foreground {
            reads.foreground -= 1;
        }
        self.tracker.changed.notify_waiters();
    }
}
