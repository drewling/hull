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

#[derive(Clone, Copy)]
pub(crate) enum LinkPolicy {
    Follow,
    Skip,
}

impl LinkPolicy {
    pub(crate) fn for_project_limit(limited: bool) -> Self {
        if limited { Self::Skip } else { Self::Follow }
    }

    pub(crate) fn follows_links(self) -> bool {
        matches!(self, Self::Follow)
    }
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
        if self.cancellation.is_cancelled() {
            return ScanStep::Cancelled;
        }
        if self.visited_entries >= max_scan_entries()
            || self.started.elapsed() >= max_scan_duration()
        {
            return ScanStep::LimitReached;
        }
        self.visited_entries += 1;
        ScanStep::Continue
    }
}

pub(crate) fn scan_budget_description() -> String {
    format!(
        "scan budget reached after {} entries or {} seconds",
        max_scan_entries(),
        max_scan_duration().as_secs()
    )
}

#[cfg(test)]
mod tests {
    use super::{ScanBudget, ScanStep};
    use tokio_util::sync::CancellationToken;

    #[test]
    fn scan_budget_observes_cancellation_between_entries() {
        let cancellation = CancellationToken::new();
        let mut budget = ScanBudget::new(cancellation.clone());

        assert_eq!(budget.visit_entry(), ScanStep::Continue);
        cancellation.cancel();
        assert_eq!(budget.visit_entry(), ScanStep::Cancelled);
    }
}
