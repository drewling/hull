use super::{ProjectLoadError, ReadAdmission, RuntimeHostData};
use hull_core::{
    AwayInterval, AwayPolicy, BriefingCursor, BriefingPage, ProjectId, SetPresenceInput,
};
use hull_runtime::{CommitReceipt, DecisionReadContext};
use std::{fmt, sync::Arc};

const PROJECT_SCOPE_PAGE_SIZE: usize = 500;
const MAX_AUTHORIZED_PROJECTS: usize = 10_000;
const PROJECT_SCOPE_ATTEMPTS: usize = 3;

#[derive(Debug)]
pub(crate) enum AwayDataError {
    ProjectData(ProjectLoadError),
    ProjectListChanged,
    NoAuthorizedProjects,
    ProjectScopeLimit,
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
            Self::ProjectScopeLimit => {
                formatter.write_str("the authorized project list exceeds the briefing limit")
            }
        }
    }
}

impl std::error::Error for AwayDataError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ProjectData(error) => Some(error),
            Self::ProjectListChanged | Self::NoAuthorizedProjects | Self::ProjectScopeLimit => None,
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

    pub async fn set_away_presence(
        &self,
        input: SetPresenceInput,
    ) -> Result<CommitReceipt, AwayDataError> {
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

    pub async fn load_away_briefing_page(
        &self,
        context: DecisionReadContext,
        interval: hull_core::AwayIntervalId,
        cursor: Option<BriefingCursor>,
    ) -> Result<BriefingPage, AwayDataError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy.into()),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped.into()),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.briefing_page(&context, interval, cursor, 50).await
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
        let mut offset = 0;
        let mut high_water = None;
        let mut projects = Vec::<ProjectId>::new();
        loop {
            let outcome = self
                .load_project_list_snapshot(offset, PROJECT_SCOPE_PAGE_SIZE)
                .await;
            let snapshot = outcome.result.map_err(AwayDataError::from)?;
            if high_water.is_some_and(|cursor| cursor != snapshot.cursor) {
                return Ok(ScopeAttempt::Changed);
            }
            high_water = Some(snapshot.cursor);
            projects.extend(snapshot.page.projects.into_iter().map(|project| project.id));
            if projects.len() > MAX_AUTHORIZED_PROJECTS {
                return Err(AwayDataError::ProjectScopeLimit);
            }
            let Some(next_offset) = snapshot.page.next_offset else {
                break;
            };
            if next_offset <= offset {
                return Ok(ScopeAttempt::Changed);
            }
            offset = next_offset;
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
