//! Decisions use the same bounded Tokio driver as project reads.
use super::{ProjectLoadError, RuntimeHostData};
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
    pub(crate) async fn set_inbox_dismissal(
        &self,
        request: hull_core::DecisionRequest,
        dismissed: bool,
    ) -> Result<(), ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime
                    .set_work_dismissals(
                        request.scope.project(),
                        std::collections::HashSet::from([hull_core::WorkDismissalIdentity {
                            work_id: request.id.to_string(),
                            revision: request.revision.get(),
                        }]),
                        hull_core::WorkDismissalKind::Inbox,
                        dismissed,
                    )
                    .await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }
    /// Counts decisions waiting on the user.
    pub async fn load_inbox_count(
        &self,
        query: impl Into<InboxQuery>,
    ) -> Result<usize, ProjectLoadError> {
        let InboxQuery {
            projects,
            include_host,
        } = query.into();
        let Some(context) = DecisionReadContext::for_local_inbox(projects, include_host) else {
            return Ok(0);
        };
        let runtime = self.runtime.clone();
        self.run_tracked_read(async move { runtime.decision_inbox_count(&context).await })
            .await
    }

    pub(crate) async fn load_scope_questions(
        &self,
        request: CommandId,
        projects: Vec<ProjectId>,
        scope: hull_core::Scope,
    ) -> InboxLoadOutcome {
        let runtime = self.runtime.clone();
        let projects = projects
            .into_iter()
            .filter(|project| *project == scope.project())
            .collect();
        let result = self
            .run_tracked_read(async move {
                let mut decisions = match DecisionReadContext::for_local_inbox(projects, false) {
                    Some(context) => runtime.decision_inbox_waiting(&context).await?,
                    None => Vec::new(),
                };
                decisions.retain(|row| {
                    matches!(row.request.scope,
                hull_core::DecisionScope::Project(child) if scope.contains(child))
                });
                Ok(DecisionInboxPage {
                    decisions,
                    next_after_id: None,
                })
            })
            .await;
        InboxLoadOutcome { request, result }
    }

    pub async fn load_inbox(
        &self,
        request: CommandId,
        query: impl Into<InboxQuery>,
        filter: DecisionInboxFilter,
        after_id: Option<DecisionId>,
    ) -> InboxLoadOutcome {
        #[cfg(feature = "offscreen-capture")]
        if after_id.is_some()
            && std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && std::env::var("HULL_CAPTURE_INBOX_PAGE_ERROR").as_deref() == Ok("1")
            && self
                .data_dir()
                .is_some_and(crate::offscreen_capture::is_marked_scratch)
        {
            return InboxLoadOutcome {
                request,
                result: Err(ProjectLoadError::Busy),
            };
        }
        let InboxQuery {
            projects,
            include_host,
        } = query.into();
        let Some(context) = DecisionReadContext::for_local_inbox(projects, include_host) else {
            return InboxLoadOutcome {
                request,
                result: Ok(DecisionInboxPage {
                    decisions: Vec::new(),
                    next_after_id: None,
                }),
            };
        };
        let runtime = self.runtime.clone();
        let result = self
            .run_tracked_read(async move {
                runtime
                    .decision_inbox_feed_page(&context, filter, after_id)
                    .await
            })
            .await;
        InboxLoadOutcome { request, result }
    }

    pub async fn load_decision_snapshot(
        &self,
        projects: Vec<ProjectId>,
        project: impl Into<Option<ProjectId>>,
        decision: DecisionId,
    ) -> Result<Option<hull_core::DecisionRecord>, ProjectLoadError> {
        let project = project.into();
        let runtime = self.runtime.clone();
        self.run_on_executor(async move {
            let context = DecisionReadContext::for_local_detail(projects, project)?;
            runtime
                .get_decision(&context, project, decision)
                .await
                .map_err(ProjectLoadError::from)
        })
        .await
    }

    pub async fn load_decision_history(
        &self,
        projects: Vec<ProjectId>,
        project: impl Into<Option<ProjectId>>,
        decision: DecisionId,
        before_id: Option<u64>,
    ) -> Result<DecisionHistoryPage, ProjectLoadError> {
        #[cfg(feature = "offscreen-capture")]
        if std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && std::env::var("HULL_CAPTURE_INBOX_HISTORY_ERROR").as_deref() == Ok("1")
            && self
                .data_dir()
                .is_some_and(crate::offscreen_capture::is_marked_scratch)
        {
            return Err(ProjectLoadError::Busy);
        }
        let project = project.into();
        let runtime = self.runtime.clone();
        self.run_tracked_read(async move {
            let context = DecisionReadContext::for_local_detail(projects, project)?;
            runtime
                .decision_history_page(&context, project, decision, before_id)
                .await
        })
        .await
    }
    /// Retry must pass the identical command. Dropping a waiter does not cancel an admitted write.
    pub async fn answer_decision(
        &self,
        input: AnswerDecisionInput,
    ) -> Result<(), AnswerSubmissionError> {
        let runtime = self.runtime.clone();
        self.tracker
            .try_read(&self.executor, async move {
                runtime.answer_decision(input).await
            })
            .await
            .map_err(|error| AnswerSubmissionError::RetrySameCommand(error.into()))?
            .map_err(AnswerSubmissionError::from)
    }
}
#[cfg(test)]
pub(super) mod tests;
