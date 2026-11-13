use super::{ProjectLoadError, ReadAdmission, RuntimeHostData};
use hull_core::{AwayBriefing, AwayInterval, AwayPolicy, ProjectId, SetPresenceInput};
use hull_runtime::DecisionReadContext;
use std::{fmt, sync::Arc};

const PROJECT_SCOPE_PAGE_SIZE: usize = 500;
const PROJECT_SCOPE_ATTEMPTS: usize = 3;

#[derive(Debug)]
pub(crate) enum AwayDataError {
    ProjectData(ProjectLoadError),
    ProjectListChanged,
    NoAuthorizedProjects,
}

impl fmt::Display for AwayDataError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProjectData(error) => write!(formatter, "{error}"),
            Self::ProjectListChanged => {
                formatter.write_str("the project list changed while preparing the briefing")
            }
            Self::NoAuthorizedProjects => {
                formatter.write_str("no authorized projects are available for the briefing")
            }
        }
    }
}

impl std::error::Error for AwayDataError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ProjectData(error) => Some(error),
            Self::ProjectListChanged | Self::NoAuthorizedProjects => None,
        }
    }
}

impl From<ProjectLoadError> for AwayDataError {
    fn from(error: ProjectLoadError) -> Self {
        Self::ProjectData(error)
    }
}

impl RuntimeHostData {
    pub(crate) fn is_accepting_reads(&self) -> bool {
        self.tracker.is_accepting()
    }

    pub async fn load_away_policy(&self) -> Result<AwayPolicy, AwayDataError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy.into()),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped.into()),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.away_policy().await
            })
            .await
            .map_err(|error| {
                AwayDataError::ProjectData(ProjectLoadError::TaskFailed(Arc::new(error)))
            })?
            .map_err(|error| AwayDataError::ProjectData(ProjectLoadError::from(error)))
    }

    pub async fn set_away_presence(&self, input: SetPresenceInput) -> Result<(), AwayDataError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy.into()),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped.into()),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.set_presence(input).await
            })
            .await
            .map_err(|error| {
                AwayDataError::ProjectData(ProjectLoadError::TaskFailed(Arc::new(error)))
            })?
            .map_err(|error| AwayDataError::ProjectData(ProjectLoadError::from(error)))
    }

    pub async fn load_latest_returned_away_interval(
        &self,
    ) -> Result<Option<AwayInterval>, AwayDataError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy.into()),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped.into()),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.latest_returned_away_interval().await
            })
            .await
            .map_err(|error| {
                AwayDataError::ProjectData(ProjectLoadError::TaskFailed(Arc::new(error)))
            })?
            .map_err(|error| AwayDataError::ProjectData(ProjectLoadError::from(error)))
    }

    pub async fn load_away_briefing(
        &self,
        context: DecisionReadContext,
        interval: hull_core::AwayIntervalId,
    ) -> Result<AwayBriefing, AwayDataError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy.into()),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped.into()),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.away_briefing(&context, interval).await
            })
            .await
            .map_err(|error| {
                AwayDataError::ProjectData(ProjectLoadError::TaskFailed(Arc::new(error)))
            })?
            .map_err(|error| AwayDataError::ProjectData(ProjectLoadError::from(error)))
    }

    pub async fn load_away_decision_context(&self) -> Result<DecisionReadContext, AwayDataError> {
        for _ in 0..PROJECT_SCOPE_ATTEMPTS {
            match self.load_away_decision_context_attempt().await? {
                ScopeAttempt::Ready(context) => return Ok(context),
                ScopeAttempt::Changed => {}
            }
        }
        Err(AwayDataError::ProjectListChanged)
    }

    async fn load_away_decision_context_attempt(&self) -> Result<ScopeAttempt, AwayDataError> {
        let mut changes = self.subscribe_changes();
        let mut offset = 0;
        let mut projects = Vec::<ProjectId>::new();
        loop {
            let page = self.load_projects(offset, PROJECT_SCOPE_PAGE_SIZE).await?;
            projects.extend(page.projects.into_iter().map(|project| project.id));
            let Some(next_offset) = page.next_offset else {
                break;
            };
            if next_offset <= offset {
                return Ok(ScopeAttempt::Changed);
            }
            offset = next_offset;
        }
        loop {
            match changes.try_recv() {
                Ok(hull_runtime::RuntimeChange::Data { .. })
                | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                    return Ok(ScopeAttempt::Changed);
                }
                Ok(hull_runtime::RuntimeChange::Run(_)) => continue,
                Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
                Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                    return Err(ProjectLoadError::ExecutorStopped.into());
                }
            }
        }
        if projects.is_empty() {
            return Err(AwayDataError::NoAuthorizedProjects);
        }
        DecisionReadContext::for_local_user(projects)
            .map(ScopeAttempt::Ready)
            .map_err(|error| AwayDataError::ProjectData(ProjectLoadError::from(error)))
    }
}

enum ScopeAttempt {
    Ready(DecisionReadContext),
    Changed,
}
