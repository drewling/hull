//! Bounded Runtime bridge for the away briefing surface.

use hull_core::{AwayIntervalId, AwayPolicy, BriefingCursor, BriefingPage, PresenceMode};
use hull_runtime::{DecisionReadContext, Runtime};

use super::{ProjectLoadError, RuntimeProjectData, bootstrap::ReadAdmission};

const BRIEFING_PAGE_LIMIT: usize = 50;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BriefingLoadError {
    Busy,
    Runtime,
    ExecutorStopped,
}

impl From<ProjectLoadError> for BriefingLoadError {
    fn from(error: ProjectLoadError) -> Self {
        match error {
            ProjectLoadError::Busy => Self::Busy,
            ProjectLoadError::Runtime => Self::Runtime,
            ProjectLoadError::ExecutorStopped => Self::ExecutorStopped,
        }
    }
}

impl From<hull_runtime::RuntimeError> for BriefingLoadError {
    fn from(_: hull_runtime::RuntimeError) -> Self {
        Self::Runtime
    }
}

pub struct BriefingLoadOutcome {
    pub result: Result<(AwayPolicy, Option<BriefingPage>), BriefingLoadError>,
}

pub struct BriefingPageOutcome {
    pub result: Result<BriefingPage, BriefingLoadError>,
}

impl RuntimeProjectData {
    /// Reads the current presence policy and, while away, its first bounded activity page.
    pub async fn load_active_briefing(&self) -> BriefingLoadOutcome {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return BriefingLoadOutcome {
                    result: Err(BriefingLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                return BriefingLoadOutcome {
                    result: Err(BriefingLoadError::ExecutorStopped),
                };
            }
        };
        let runtime = self.runtime.clone();
        let project = self.project;
        let result = self
            .executor
            .spawn(async move {
                let _guard = guard;
                let policy = runtime
                    .away_policy()
                    .await
                    .map_err(BriefingLoadError::from)?;
                let page = match (policy.mode, policy.active_interval) {
                    (PresenceMode::Away, Some(interval)) => {
                        let context = DecisionReadContext::for_local_user(vec![project])
                            .map_err(BriefingLoadError::from)?;
                        Some(
                            runtime
                                .briefing_page(&context, interval, None, BRIEFING_PAGE_LIMIT)
                                .await
                                .map_err(BriefingLoadError::from)?,
                        )
                    }
                    _ => None,
                };
                Ok::<_, BriefingLoadError>((policy, page))
            })
            .await
            .map_err(|_| BriefingLoadError::ExecutorStopped)
            .and_then(|result| result.map_err(BriefingLoadError::from));
        BriefingLoadOutcome { result }
    }

    /// Reads the next Store-validated page for the interval selected by the first read.
    pub async fn load_briefing_page(
        &self,
        interval: AwayIntervalId,
        cursor: BriefingCursor,
    ) -> BriefingPageOutcome {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return BriefingPageOutcome {
                    result: Err(BriefingLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                return BriefingPageOutcome {
                    result: Err(BriefingLoadError::ExecutorStopped),
                };
            }
        };
        let runtime: Runtime = self.runtime.clone();
        let project = self.project;
        let result = self
            .executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(vec![project])
                    .map_err(BriefingLoadError::from)?;
                runtime
                    .briefing_page(&context, interval, Some(cursor), BRIEFING_PAGE_LIMIT)
                    .await
                    .map_err(BriefingLoadError::from)
            })
            .await
            .map_err(|_| BriefingLoadError::ExecutorStopped)
            .and_then(|result| result);
        BriefingPageOutcome { result }
    }
}
