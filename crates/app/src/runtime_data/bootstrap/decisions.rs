//! Decisions use the same bounded Tokio driver as project reads.
#[cfg(test)]
use super::RuntimeProjectData;
use super::{ProjectLoadError, ReadAdmission, RuntimeHostData};
use hull_core::{AnswerDecisionInput, CommandId, DecisionHistoryPage, DecisionId, ProjectId};
use hull_runtime::{AnswerRejection, DecisionInboxFilter, DecisionInboxPage};
use hull_runtime::{DecisionReadContext, RuntimeError};

#[derive(Debug)]
pub enum AnswerSubmissionError {
    Rejected(AnswerRejection),
    RetrySameCommand(ProjectLoadError),
}
impl From<RuntimeError> for AnswerSubmissionError {
    fn from(error: RuntimeError) -> Self {
        // These answer_decision errors exit before transaction commit. Replay is checked first.
        // Everything else, including future Runtime errors, retains the original command.
        let Some(rejection) = error.answer_rejection() else {
            return Self::RetrySameCommand(ProjectLoadError::from(error));
        };
        Self::Rejected(rejection)
    }
}

pub(crate) struct InboxQuery {
    pub projects: Vec<ProjectId>,
    pub include_host: bool,
}

impl From<Vec<ProjectId>> for InboxQuery {
    fn from(projects: Vec<ProjectId>) -> Self {
        Self {
            projects,
            include_host: false,
        }
    }
}

pub struct InboxLoadOutcome {
    pub request: CommandId,
    pub result: Result<DecisionInboxPage, ProjectLoadError>,
}

impl RuntimeHostData {
    /// Counts decisions waiting on the user.
    pub async fn load_inbox_count(
        &self,
        query: impl Into<InboxQuery>,
    ) -> Result<usize, ProjectLoadError> {
        let InboxQuery {
            projects,
            include_host,
        } = query.into();
        if projects.is_empty() && !include_host {
            return Ok(0);
        }
        let guard = self
            .tracker
            .begin_when_available()
            .await
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        let runtime = self.runtime.clone();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            let context = if include_host {
                DecisionReadContext::for_local_user_including_host(projects)
            } else {
                DecisionReadContext::for_local_user(projects)?
            };
            runtime.decision_inbox_count(&context).await
        });
        tokio_util::task::AbortOnDropHandle::new(task)
            .await
            .map_err(super::map_join_error)
            .and_then(|result| result.map_err(ProjectLoadError::from))
    }

    pub async fn load_handling_inbox(
        &self,
        query: impl Into<InboxQuery>,
        previously_loaded: usize,
    ) -> Result<(usize, DecisionInboxPage), ProjectLoadError> {
        let InboxQuery {
            projects,
            include_host,
        } = query.into();
        let mut retained = DecisionInboxPage {
            decisions: Vec::new(),
            next_after_id: None,
        };
        let mut cursor = None;
        let mut count = 0usize;
        let retain_limit = previously_loaded.max(100);
        loop {
            let page = self
                .load_inbox(
                    CommandId::new(),
                    InboxQuery {
                        projects: projects.clone(),
                        include_host,
                    },
                    DecisionInboxFilter::InProgressElsewhere,
                    cursor,
                )
                .await
                .result?;
            count = count.saturating_add(page.decisions.len());
            cursor = page.next_after_id;
            if retained.decisions.len() < retain_limit {
                retained.next_after_id = cursor;
                retained.decisions.extend(page.decisions);
            }
            if cursor.is_none() {
                return Ok((count, retained));
            }
        }
    }

    pub async fn load_inbox(
        &self,
        request: CommandId,
        query: impl Into<InboxQuery>,
        filter: DecisionInboxFilter,
        after_id: Option<DecisionId>,
    ) -> InboxLoadOutcome {
        let InboxQuery {
            projects,
            include_host,
        } = query.into();
        if projects.is_empty() && !include_host {
            return InboxLoadOutcome {
                request,
                result: Ok(DecisionInboxPage {
                    decisions: Vec::new(),
                    next_after_id: None,
                }),
            };
        }
        let Some(guard) = self.tracker.begin_when_available().await else {
            return InboxLoadOutcome {
                request,
                result: Err(ProjectLoadError::ExecutorStopped),
            };
        };
        let runtime = self.runtime.clone();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            let context = if include_host {
                DecisionReadContext::for_local_user_including_host(projects)
            } else {
                DecisionReadContext::for_local_user(projects)?
            };
            runtime
                .decision_inbox_page(&context, filter, after_id, 100)
                .await
        });
        let result = tokio_util::task::AbortOnDropHandle::new(task)
            .await
            .map_err(super::map_join_error)
            .and_then(|r| r.map_err(ProjectLoadError::from));
        InboxLoadOutcome { request, result }
    }

    pub async fn load_decision_snapshot(
        &self,
        projects: Vec<ProjectId>,
        project: impl Into<Option<ProjectId>>,
        decision: DecisionId,
    ) -> Result<Option<hull_core::DecisionRecord>, ProjectLoadError> {
        let project = project.into();
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        let runtime = self.runtime.clone();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            let context = if project.is_none() {
                DecisionReadContext::for_local_user_including_host(projects)
            } else {
                DecisionReadContext::for_local_user(projects)?
            };
            runtime.get_decision(&context, project, decision).await
        });
        tokio_util::task::AbortOnDropHandle::new(task)
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn load_decision_history(
        &self,
        projects: Vec<ProjectId>,
        project: impl Into<Option<ProjectId>>,
        decision: DecisionId,
        before_id: Option<u64>,
    ) -> Result<DecisionHistoryPage, ProjectLoadError> {
        let project = project.into();
        let guard = self
            .tracker
            .begin_when_available()
            .await
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        let runtime = self.runtime.clone();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            let context = if project.is_none() {
                DecisionReadContext::for_local_user_including_host(projects)
            } else {
                DecisionReadContext::for_local_user(projects)?
            };
            runtime
                .decision_history_page(&context, project, decision, before_id, 100)
                .await
        });
        tokio_util::task::AbortOnDropHandle::new(task)
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }
    /// Retry must pass the identical command. Dropping a waiter does not cancel an admitted write.
    pub async fn answer_decision(
        &self,
        input: AnswerDecisionInput,
    ) -> Result<(), AnswerSubmissionError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(g) => g,
            ReadAdmission::Busy => {
                return Err(AnswerSubmissionError::RetrySameCommand(
                    ProjectLoadError::Busy,
                ));
            }
            ReadAdmission::Closed => {
                return Err(AnswerSubmissionError::RetrySameCommand(
                    ProjectLoadError::ExecutorStopped,
                ));
            }
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.answer_decision(input).await
            })
            .await
            .map_err(|error| AnswerSubmissionError::RetrySameCommand(super::map_join_error(error)))?
            .map_err(AnswerSubmissionError::from)
    }
}
#[cfg(test)]
pub(super) mod tests;
