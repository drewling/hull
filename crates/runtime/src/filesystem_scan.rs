use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub(crate) fn max_scan_entries() -> usize {
    10_000
}

fn max_scan_duration() -> Duration {
    Duration::from_secs(2)
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ScanStep {
    Continue,
    LimitReached,
    Cancelled,
}

pub(crate) struct ScanBudget {
    started: Instant,
    visited_entries: usize,
    cancellation: CancellationToken,
}

impl ScanBudget {
    pub(crate) fn new(cancellation: CancellationToken) -> Self {
        Self {
            started: Instant::now(),
            visited_entries: 0,
            cancellation,
        }
    }

    pub(crate) fn visit_entry(&mut self) -> ScanStep {
        let step = self.status();
        if step != ScanStep::Continue {
            return step;
        }
        if self.visited_entries >= max_scan_entries() {
            return ScanStep::LimitReached;
        }
        self.visited_entries += 1;
        ScanStep::Continue
    }

    /// Cancellation and the deadline, without counting an entry; long reads within one entry check this.
    pub(crate) fn status(&self) -> ScanStep {
        if self.cancellation.is_cancelled() {
            ScanStep::Cancelled
        } else if self.started.elapsed() >= max_scan_duration() {
            ScanStep::LimitReached
        } else {
            ScanStep::Continue
        }
    }
}

pub(crate) fn scan_budget_description() -> String {
    format!(
        "scan budget reached after {} entries or {} seconds",
        max_scan_entries(),
        max_scan_duration().as_secs()
    )
}
