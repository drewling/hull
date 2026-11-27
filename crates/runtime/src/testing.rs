//! Scripted providers and helpers for observing durable run admission in tests.

pub use crate::read_admission::{foreground_read_count, has_cancellable_operations};
pub use crate::wake_scan::{
    ScanOutcome, defer_host_dispatch_error, handle_dispatch_error, scan_due_wakes,
};
pub use hull_providers::testing::*;

use crate::{RunChange, Runtime, RuntimeChange};
use hull_core::RunState;
use tokio::sync::broadcast::{
    Receiver,
    error::{RecvError, TryRecvError},
};

pub struct RunStarts(Receiver<RuntimeChange>);

impl RunStarts {
    pub async fn recv(&mut self) -> Result<RunChange, RecvError> {
        loop {
            if let RuntimeChange::Run(run) = self.0.recv().await?
                && run.state == Some(RunState::Running)
            {
                return Ok(run);
            }
        }
    }

    pub fn try_recv(&mut self) -> Result<RunChange, TryRecvError> {
        loop {
            if let RuntimeChange::Run(run) = self.0.try_recv()?
                && run.state == Some(RunState::Running)
            {
                return Ok(run);
            }
        }
    }
}

#[must_use]
pub fn run_starts(runtime: &Runtime) -> RunStarts {
    RunStarts(runtime.subscribe_changes())
}
