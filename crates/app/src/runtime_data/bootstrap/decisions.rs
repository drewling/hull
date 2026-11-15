//! Decisions use the same bounded Tokio driver as project reads.
#[cfg(test)]
use super::RuntimeProjectData;
use super::{ProjectLoadError, ReadAdmission, RuntimeHostData};
use crate::decisions::AnswerRejection;
use hull_core::{CommandId, DecisionHistoryPage, DecisionId, ProjectId};
use hull_runtime::{AnswerDecisionInput, DecisionInboxFilter, DecisionInboxPage};
use hull_runtime::{DecisionReadContext, ReviewLinkActivation, RuntimeError};

#[derive(Debug)]
pub enum AnswerSubmissionError {
    Rejected(AnswerRejection),
    RetrySameCommand(ProjectLoadError),
}
impl From<RuntimeError> for AnswerSubmissionError {
    fn from(error: RuntimeError) -> Self {
        // These answer_decision errors exit before transaction commit. Replay is checked first.
        // Everything else, including future Runtime errors, retains the original command.
        let rejection = match error.store_error_kind() {
            Some(hull_runtime::RuntimeStoreErrorKind::DecisionInvalid) => {
                AnswerRejection::InvalidAnswer
            }
            Some(hull_runtime::RuntimeStoreErrorKind::DecisionRevisionConflict) => {
                AnswerRejection::QuestionChanged
            }
            Some(hull_runtime::RuntimeStoreErrorKind::DecisionNotFound) => {
                AnswerRejection::QuestionUnavailable
            }
            Some(hull_runtime::RuntimeStoreErrorKind::DecisionNotAuthorized) => {
                AnswerRejection::NotAuthorized
            }
            Some(hull_runtime::RuntimeStoreErrorKind::DecisionBlockerChanged) => {
                AnswerRejection::BlockerChanged
            }
            _ => return Self::RetrySameCommand(ProjectLoadError::from(error)),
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
            let mut after_id = None;
            let mut count = 0usize;
            loop {
                let page = runtime
                    .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, after_id, 100)
                    .await?;
                count = count.saturating_add(page.decisions.len());
                after_id = page.next_after_id;
                if after_id.is_none() {
                    return Ok::<usize, RuntimeError>(count);
                }
            }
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

    pub async fn authorized_review_link_activation(
        &self,
        projects: Vec<ProjectId>,
        project: impl Into<Option<ProjectId>>,
        decision: DecisionId,
        selected: hull_core::ReviewLink,
    ) -> Result<Option<ReviewLinkActivation>, ProjectLoadError> {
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
                .authorized_review_link_activation(&context, project, decision, &selected)
                .await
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
pub(super) mod tests {
    use super::super::MAX_ACTIVE_READS;
    use super::super::tests::block_on_without_tokio;
    use super::*;
    use hull_runtime::{AnswerDecisionInput, Store};

    #[test]
    fn answer_errors_only_release_command_on_definitive_store_rejection() {
        use hull_runtime::{RuntimeError, StoreError};
        for (error, expected) in [
            (
                StoreError::RevisionConflict,
                AnswerRejection::QuestionChanged,
            ),
            (
                StoreError::DecisionNotFound,
                AnswerRejection::QuestionUnavailable,
            ),
            (
                StoreError::DecisionNotAuthorized,
                AnswerRejection::NotAuthorized,
            ),
            (
                StoreError::DecisionBlockerChanged,
                AnswerRejection::BlockerChanged,
            ),
            (StoreError::InvalidDecision, AnswerRejection::InvalidAnswer),
        ] {
            match AnswerSubmissionError::from(RuntimeError::Store(error)) {
                AnswerSubmissionError::Rejected(actual) => assert_eq!(actual, expected),
                other @ AnswerSubmissionError::RetrySameCommand(_) => {
                    panic!("expected definitive rejection, got {other:?}");
                }
            }
        }
        for error in [
            RuntimeError::ShuttingDown,
            RuntimeError::StoreWorkerFailed,
            RuntimeError::Store(StoreError::CommandPayloadConflict),
            RuntimeError::Store(StoreError::Poisoned),
        ] {
            assert!(matches!(
                AnswerSubmissionError::from(error),
                AnswerSubmissionError::RetrySameCommand(ProjectLoadError::Runtime(_))
            ));
        }
    }

    #[test]
    fn wrapped_answer_errors_keep_direct_only_retries_and_invalid_decision_rejection() {
        use hull_runtime::{RuntimeError, StoreError};
        for wrapped in [
            StoreError::RevisionConflict,
            StoreError::DecisionNotFound,
            StoreError::DecisionNotAuthorized,
            StoreError::DecisionBlockerChanged,
        ] {
            let error = RuntimeError::Store(StoreError::caused(
                wrapped,
                std::io::Error::other("wrapped store failure"),
            ));
            assert!(matches!(
                AnswerSubmissionError::from(error),
                AnswerSubmissionError::RetrySameCommand(ProjectLoadError::Runtime(_))
            ));
        }
        let wrapped_invalid = RuntimeError::Store(StoreError::caused(
            StoreError::InvalidDecision,
            std::io::Error::other("wrapped invalid decision"),
        ));
        assert!(matches!(
            AnswerSubmissionError::from(wrapped_invalid),
            AnswerSubmissionError::Rejected(AnswerRejection::InvalidAnswer)
        ));
    }

    pub(crate) fn create_routed_question(
        data: &RuntimeProjectData,
        store: &Store,
    ) -> AnswerDecisionInput {
        use hull_core::*;
        use hull_runtime::{AdvanceDecisionRouteInput, CreateDecisionInput};
        let runtime = data.runtime.clone();
        let store = store.clone();
        let project = data.project();
        let seat = SeatId::new();
        let task = TaskId::new();
        let (mut snapshot, mut answer) = crate::decisions::test_support::fixture();
        let setup = data.executor.spawn(async move {
            runtime
                .create_seat(
                    CommandId::new(),
                    project,
                    seat,
                    "Requester".into(),
                    "worker".into(),
                )
                .await
                .unwrap();
            runtime
                .create_work(CreateWorkInput {
                    command_id: CommandId::new(),
                    task,
                    scope: Scope::new(project, None, None).unwrap(),
                    title: "Choose a route".into(),
                    outcome: "Continue work".into(),
                    done_condition: "Answer received".into(),
                    owner: seat,
                    source_revision: None,
                })
                .await
                .unwrap();
            let now = Timestamp::now();
            snapshot.request.scope =
                hull_core::DecisionScope::Project(Scope::new(project, None, None).unwrap());
            snapshot.request.origin = DecisionOrigin {
                task: Some(task),
                requester: seat,
            };
            snapshot.request.route = vec![
                DecisionRouteHop {
                    holder: Actor::Seat(seat),
                    entered_at: now,
                    state: DecisionHopState::Current,
                },
                DecisionRouteHop {
                    holder: Actor::User,
                    entered_at: now,
                    state: DecisionHopState::Waiting,
                },
            ];
            let id = snapshot.request.id;
            store
                .create_decision(CreateDecisionInput {
                    command_id: CommandId::new(),
                    actor: Actor::Seat(seat),
                    owner: seat,
                    request: snapshot.request,
                })
                .unwrap();
            store
                .advance_decision_route(AdvanceDecisionRouteInput {
                    command_id: CommandId::new(),
                    decision: id,
                    expected_revision: DecisionRevision::FIRST,
                    actor: Actor::Seat(seat),
                    owner: Some(seat),
                    user_override_reason: None,
                })
                .unwrap();
            answer.answer.expected_revision = DecisionRevision::new(2).unwrap();
            answer
        });
        block_on_without_tokio(setup).unwrap()
    }

    #[test]
    fn routed_question_answer_uses_public_runtime_and_sqlite() {
        let (_root, store, runtime, executor, data) =
            super::super::test_support::decision_runtime_fixture();
        let project = data.project();
        let answer = create_routed_question(&data, &store);
        let inbox = block_on_without_tokio(data.load_inbox(
            CommandId::new(),
            vec![project],
            DecisionInboxFilter::WaitingOnYou,
            None,
        ))
        .result
        .unwrap();
        assert_eq!(inbox.decisions.len(), 1);
        assert_eq!(inbox.decisions[0].request.id, answer.answer.decision);
        assert_eq!(
            block_on_without_tokio(data.load_inbox_count(vec![project])).unwrap(),
            1
        );
        block_on_without_tokio(data.answer_decision(answer.clone())).unwrap();
        let profile = executor.block_on(runtime.user_profile()).unwrap();
        assert_eq!(profile.evidence.len(), 1);
        assert!(profile.evidence[0].text.contains("Keep"));
        assert_eq!(
            block_on_without_tokio(data.load_inbox(
                CommandId::new(),
                vec![project],
                DecisionInboxFilter::WaitingOnYou,
                None
            ))
            .result
            .unwrap()
            .decisions
            .len(),
            0
        );
        assert_eq!(
            block_on_without_tokio(data.load_inbox(
                CommandId::new(),
                vec![project],
                DecisionInboxFilter::Answered,
                None
            ))
            .result
            .unwrap()
            .decisions
            .len(),
            1
        );
        assert_eq!(
            block_on_without_tokio(data.load_inbox_count(vec![project])).unwrap(),
            0
        );
        assert_ne!(
            block_on_without_tokio(data.load_decision_history(
                vec![project],
                project,
                answer.answer.decision,
                None
            ))
            .unwrap()
            .items
            .len(),
            0
        );
        drop(data);
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }

    #[test]
    fn handling_count_is_exact_beyond_the_first_bounded_page() {
        use hull_core::{Actor, CommandId, Scope, SeatId};
        use hull_runtime::CreateDecisionInput;

        let (_root, store, runtime, executor, data) =
            super::super::test_support::decision_runtime_fixture();
        let project = data.project();
        let seat = SeatId::new();
        executor
            .block_on(runtime.create_seat(
                CommandId::new(),
                project,
                seat,
                "Worker".into(),
                "worker".into(),
            ))
            .unwrap();
        for _ in 0..101 {
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            snapshot.request.scope = hull_core::DecisionScope::Project(Scope::of_project(project));
            snapshot.request.origin.requester = seat;
            snapshot.request.route[0].holder = Actor::Seat(seat);
            store
                .create_decision(CreateDecisionInput {
                    command_id: CommandId::new(),
                    actor: Actor::Seat(seat),
                    owner: seat,
                    request: snapshot.request,
                })
                .unwrap();
        }
        let (count, first) =
            block_on_without_tokio(data.load_handling_inbox(vec![project], 0)).unwrap();
        assert_eq!(count, 101);
        assert_eq!(first.decisions.len(), 100);
        let cursor = first.next_after_id.expect("first page has more");
        let next = block_on_without_tokio(data.load_inbox(
            CommandId::new(),
            vec![project],
            DecisionInboxFilter::InProgressElsewhere,
            Some(cursor),
        ))
        .result
        .unwrap();
        assert_eq!(next.decisions.len(), 1);
        assert!(next.next_after_id.is_none());
        let (count, retained) =
            block_on_without_tokio(data.load_handling_inbox(vec![project], 101)).unwrap();
        assert_eq!(count, 101);
        assert_eq!(retained.decisions.len(), 101);
        assert!(retained.next_after_id.is_none());
        drop(data);
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }

    #[test]
    fn inbox_count_tracks_questions_still_waiting_on_the_user() {
        let (_root, store, runtime, executor, data) =
            super::super::test_support::decision_runtime_fixture();
        let project = data.project();
        let answered = create_routed_question(&data, &store);
        create_routed_question(&data, &store);

        assert_eq!(
            block_on_without_tokio(data.load_inbox_count(vec![project])).unwrap(),
            2
        );
        block_on_without_tokio(data.answer_decision(answered)).unwrap();
        assert_eq!(
            block_on_without_tokio(data.load_inbox_count(vec![project])).unwrap(),
            1
        );

        drop(data);
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }

    #[test]
    fn real_sqlite_bridge_runs_without_tokio_on_ui_thread() {
        let root = std::env::temp_dir().join(format!("hull-decisions-{}", uuid::Uuid::now_v7()));
        let mut host = crate::runtime_data::test_support::start_test_host(root.clone()).unwrap();
        let data = super::super::test_support::create_host_project(&host);
        let projects = vec![data.project()];
        let request = CommandId::new();
        let outcome = block_on_without_tokio(data.load_inbox(
            request,
            projects.clone(),
            DecisionInboxFilter::WaitingOnYou,
            None,
        ));
        assert_eq!(outcome.request, request);
        assert_eq!(outcome.result.unwrap().decisions.len(), 0);
        assert_eq!(
            block_on_without_tokio(data.load_inbox_count(projects.clone()),).unwrap(),
            0
        );
        let invalid = block_on_without_tokio(data.load_inbox(
            request,
            vec![],
            DecisionInboxFilter::WaitingOnYou,
            None,
        ));
        assert_eq!(invalid.result.unwrap().decisions, Vec::default());
        assert_eq!(
            block_on_without_tokio(data.load_decision_history(
                projects.clone(),
                data.project(),
                DecisionId::new(),
                None
            ))
            .unwrap()
            .items
            .len(),
            0
        );
        let (_, input) = crate::decisions::test_support::fixture();
        assert!(matches!(
            block_on_without_tokio(data.answer_decision(input.clone())),
            Err(AnswerSubmissionError::Rejected(
                AnswerRejection::QuestionUnavailable
            ))
        ));
        let guards: Vec<_> = (0..MAX_ACTIVE_READS)
            .map(|_| match data.tracker.begin() {
                ReadAdmission::Acquired(g) => g,
                _ => panic!("slot should be free"),
            })
            .collect();
        assert!(matches!(
            block_on_without_tokio(data.answer_decision(input.clone())),
            Err(AnswerSubmissionError::RetrySameCommand(
                ProjectLoadError::Busy
            ))
        ));
        drop(guards);
        host.shutdown_and_join();
        let stopped = block_on_without_tokio(data.load_inbox(
            request,
            projects,
            DecisionInboxFilter::WaitingOnYou,
            None,
        ));
        assert!(matches!(
            stopped.result,
            Err(ProjectLoadError::ExecutorStopped)
        ));
        assert!(matches!(
            block_on_without_tokio(data.answer_decision(input)),
            Err(AnswerSubmissionError::RetrySameCommand(
                ProjectLoadError::ExecutorStopped
            ))
        ));
        drop(data);
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }
}
