//! Decisions use the same bounded Tokio driver as project reads.
#[cfg(test)]
use super::RuntimeProjectData;
use super::{ProjectLoadError, ReadAdmission, RuntimeHostData};
use crate::decisions::AnswerRejection;
use hull_core::{
    CommandId, DecisionId, DecisionSnapshot, EventCursor, EvidenceEpisode, EvidenceEpisodeId,
    ModelScope, ProjectId, UserModelId,
};
#[cfg(test)]
use hull_runtime::RuntimeCommand;
use hull_runtime::{
    AnswerDecisionInput, AnswerDecisionSubmission, DecisionHistoryCursor, DecisionHistoryPage,
    DecisionInboxCursor, DecisionInboxFilter, DecisionInboxPage, DecisionOutboxCursor,
    DecisionOutboxPage, ReviewLinkActivation,
};
use hull_runtime::{DecisionReadContext, RuntimeError, TransitionDecisionProposalInput};
use std::collections::HashSet;

#[derive(Debug)]
pub enum AnswerSubmissionError {
    Rejected(AnswerRejection),
    RetrySameCommand(ProjectLoadError),
}
impl From<RuntimeError> for AnswerSubmissionError {
    fn from(error: RuntimeError) -> Self {
        // These answer_decision errors exit before transaction commit. Replay is checked first.
        // Everything else, including future Runtime errors, retains the original command.
        let rejection = match &error {
            RuntimeError::Store(error)
                if error.is_kind(&hull_runtime::StoreError::InvalidDecision) =>
            {
                AnswerRejection::InvalidAnswer
            }
            RuntimeError::Store(hull_runtime::StoreError::RevisionConflict) => {
                AnswerRejection::QuestionChanged
            }
            RuntimeError::Store(hull_runtime::StoreError::DecisionNotFound) => {
                AnswerRejection::QuestionUnavailable
            }
            RuntimeError::Store(hull_runtime::StoreError::DecisionNotAuthorized) => {
                AnswerRejection::NotAuthorized
            }
            RuntimeError::Store(hull_runtime::StoreError::DecisionBlockerChanged) => {
                AnswerRejection::BlockerChanged
            }
            _ => return Self::RetrySameCommand(ProjectLoadError::from(error)),
        };
        Self::Rejected(rejection)
    }
}

pub struct InboxLoadOutcome {
    pub request: CommandId,
    pub result: Result<DecisionInboxPage, ProjectLoadError>,
}

pub struct InboxCountOutcome {
    pub result: Result<usize, ProjectLoadError>,
}

pub struct ProposalEvidenceOutcome {
    pub result: Result<Vec<EvidenceEpisode>, ProjectLoadError>,
}

pub enum ProposalTransitionError {
    Stale,
    Retry(ProjectLoadError),
}

impl RuntimeHostData {
    pub async fn load_proposal_evidence(
        &self,
        model: UserModelId,
        scope: ModelScope,
        ids: Vec<EvidenceEpisodeId>,
    ) -> ProposalEvidenceOutcome {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return ProposalEvidenceOutcome {
                    result: Err(ProjectLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                return ProposalEvidenceOutcome {
                    result: Err(ProjectLoadError::ExecutorStopped),
                };
            }
        };
        let runtime = self.runtime.clone();
        let result = self
            .executor
            .spawn(async move {
                let _guard = guard;
                runtime.user_model_evidence_by_ids(model, scope, ids).await
            })
            .await
            .map_err(super::map_join_error)
            .and_then(|result| result.map_err(ProjectLoadError::from));
        ProposalEvidenceOutcome { result }
    }

    pub async fn transition_model_proposal(
        &self,
        input: TransitionDecisionProposalInput,
    ) -> Result<hull_runtime::DecisionModelProposalReceipt, ProposalTransitionError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return Err(ProposalTransitionError::Retry(ProjectLoadError::Busy));
            }
            ReadAdmission::Closed => {
                return Err(ProposalTransitionError::Retry(
                    ProjectLoadError::ExecutorStopped,
                ));
            }
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.transition_decision_proposal(input).await
            })
            .await
            .map_err(|error| ProposalTransitionError::Retry(super::map_join_error(error)))?
            .map_err(|error| match error {
                RuntimeError::Store(
                    hull_runtime::StoreError::RevisionConflict
                    | hull_runtime::StoreError::DecisionNotFound,
                ) => ProposalTransitionError::Stale,
                _ => ProposalTransitionError::Retry(ProjectLoadError::from(error)),
            })
    }

    /// Counts waiting decisions except snoozed IDs that are still present in the waiting view.
    pub async fn load_inbox_count_excluding(
        &self,
        projects: Vec<ProjectId>,
        excluded_decisions: HashSet<DecisionId>,
    ) -> InboxCountOutcome {
        if projects.is_empty() {
            return InboxCountOutcome { result: Ok(0) };
        }
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return InboxCountOutcome {
                    result: Err(ProjectLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                return InboxCountOutcome {
                    result: Err(ProjectLoadError::ExecutorStopped),
                };
            }
        };
        let runtime = self.runtime.clone();
        let result = self
            .executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(projects)?;
                let mut cursor = None;
                let mut count = 0usize;
                loop {
                    let page = runtime
                        .decision_inbox_page(
                            &context,
                            DecisionInboxFilter::WaitingOnYou,
                            cursor,
                            100,
                        )
                        .await?;
                    count = count.saturating_add(
                        page.decisions
                            .iter()
                            .filter(|decision| !excluded_decisions.contains(&decision.request.id))
                            .count(),
                    );
                    cursor = page.next;
                    if cursor.is_none() {
                        return Ok::<usize, RuntimeError>(count);
                    }
                }
            })
            .await
            .map_err(super::map_join_error)
            .and_then(|result| result.map_err(ProjectLoadError::from));
        InboxCountOutcome { result }
    }

    pub async fn load_inbox(
        &self,
        request: CommandId,
        projects: Vec<ProjectId>,
        filter: DecisionInboxFilter,
        cursor: Option<DecisionInboxCursor>,
    ) -> InboxLoadOutcome {
        if projects.is_empty() {
            return InboxLoadOutcome {
                request,
                result: Ok(DecisionInboxPage {
                    decisions: Vec::new(),
                    high_water: EventCursor::ZERO,
                    next: None,
                }),
            };
        }
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(g) => g,
            ReadAdmission::Busy => {
                return InboxLoadOutcome {
                    request,
                    result: Err(ProjectLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                return InboxLoadOutcome {
                    request,
                    result: Err(ProjectLoadError::ExecutorStopped),
                };
            }
        };
        let runtime = self.runtime.clone();
        let result = self
            .executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(projects)?;
                runtime
                    .decision_inbox_page(&context, filter, cursor, 100)
                    .await
            })
            .await
            .map_err(super::map_join_error)
            .and_then(|r| r.map_err(ProjectLoadError::from));
        InboxLoadOutcome { request, result }
    }

    pub async fn load_decision_snapshot(
        &self,
        projects: Vec<ProjectId>,
        project: ProjectId,
        decision: DecisionId,
    ) -> Result<Option<DecisionSnapshot>, ProjectLoadError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(projects)?;
                runtime.get_decision(&context, project, decision).await
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn authorized_review_link_activation(
        &self,
        projects: Vec<ProjectId>,
        project: ProjectId,
        decision: DecisionId,
        selected: hull_core::ReviewLink,
    ) -> Result<Option<ReviewLinkActivation>, ProjectLoadError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(projects)?;
                runtime
                    .authorized_review_link_activation(&context, project, decision, &selected)
                    .await
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn load_decision_history(
        &self,
        projects: Vec<ProjectId>,
        project: ProjectId,
        decision: DecisionId,
        cursor: Option<DecisionHistoryCursor>,
    ) -> Result<DecisionHistoryPage, ProjectLoadError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(g) => g,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(projects)?;
                runtime
                    .decision_history_page(&context, project, decision, cursor, 100)
                    .await
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }
    pub async fn load_decision_notifications(
        &self,
        projects: Vec<ProjectId>,
        cursor: Option<DecisionOutboxCursor>,
    ) -> Result<DecisionOutboxPage, ProjectLoadError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(g) => g,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(projects)?;
                runtime.decision_outbox_page(&context, cursor, 100).await
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }
    /// Retry must pass the identical command. Dropping a waiter does not cancel an admitted write.
    pub async fn answer_decision(
        &self,
        input: AnswerDecisionInput,
    ) -> Result<AnswerDecisionSubmission, AnswerSubmissionError> {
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
                runtime.answer_decision_with_learning(input).await
            })
            .await
            .map_err(|error| AnswerSubmissionError::RetrySameCommand(super::map_join_error(error)))?
            .map_err(AnswerSubmissionError::from)
    }
}
#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::block_on_without_tokio;
    use super::super::{MAX_ACTIVE_READS, RuntimeHost};
    use super::*;

    #[test]
    fn answer_errors_only_release_command_on_definitive_store_rejection() {
        use hull_runtime::RuntimeError;
        use hull_runtime::StoreError;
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

    pub(crate) fn create_routed_question(data: &RuntimeProjectData) -> AnswerDecisionInput {
        use hull_core::*;
        use hull_runtime::{AdvanceDecisionRouteInput, CreateDecisionInput, CreateWorkInput};
        let runtime = data.runtime.clone();
        let project = data.project();
        let seat = SeatId::new();
        let task = TaskId::new();
        let item = QueueItemId::new();
        let (mut snapshot, mut answer) = crate::decisions::tests::fixture();
        let setup = data.executor.spawn(async move {
            runtime
                .submit(RuntimeCommand::CreateSeat {
                    command_id: CommandId::new(),
                    project,
                    seat,
                    name: "Requester".into(),
                    role: "worker".into(),
                })
                .await
                .unwrap();
            runtime
                .submit(RuntimeCommand::CreateWork {
                    input: CreateWorkInput {
                        command_id: CommandId::new(),
                        task,
                        scope: Scope::new(project, None, None).unwrap(),
                        title: "Choose a route".into(),
                        outcome: "Continue work".into(),
                        done_condition: "Answer received".into(),
                        first_obligation: item,
                        owner: seat,
                        source_revision: None,
                    },
                })
                .await
                .unwrap();
            let now = Timestamp::now();
            let fence = runtime
                .acquire_owner(
                    project,
                    seat,
                    "app-answer-test".into(),
                    Timestamp::from_utc(now.as_utc() + std::time::Duration::from_secs(300)),
                )
                .await
                .unwrap()
                .fence;
            snapshot.request.scope = Scope::new(project, None, None).unwrap();
            snapshot.request.origin = DecisionOrigin {
                task: Some(task),
                obligation: Some(item),
                requester: seat,
                requester_generation: fence.generation,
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
            runtime
                .submit(RuntimeCommand::CreateDecision(CreateDecisionInput {
                    command_id: CommandId::new(),
                    actor: Actor::Seat(seat),
                    fence,
                    request: snapshot.request,
                }))
                .await
                .unwrap();
            runtime
                .submit(RuntimeCommand::AdvanceDecisionRoute(
                    AdvanceDecisionRouteInput {
                        command_id: CommandId::new(),
                        decision: id,
                        expected_revision: DecisionRevision::FIRST,
                        actor: Actor::Seat(seat),
                        fence: Some(fence),
                        user_override_reason: None,
                    },
                ))
                .await
                .unwrap();
            runtime
                .release_owner(project, fence, "app-answer-test".into())
                .await
                .unwrap();
            answer.answer.expected_revision = DecisionRevision::new(2).unwrap();
            answer
        });
        block_on_without_tokio(setup).unwrap()
    }

    fn enable_project_learning(data: &RuntimeProjectData, project: ProjectId) -> UserModelId {
        let runtime = data.runtime.clone();
        let setup = data.executor.spawn(async move {
            let model = runtime
                .get_or_create_default_user_model(ModelScope::Project(project))
                .await
                .unwrap();
            runtime
                .set_user_model_controls(
                    CommandId::new(),
                    model.model,
                    ModelScope::Project(project),
                    model.state_revision,
                    hull_core::LearningControls::new(true, true),
                )
                .await
                .unwrap();
            model.model
        });
        block_on_without_tokio(setup).unwrap()
    }

    fn assert_manual_answer_was_learned(
        data: &RuntimeProjectData,
        project: ProjectId,
        model: UserModelId,
    ) {
        let runtime = data.runtime.clone();
        let evidence = block_on_without_tokio(data.executor.spawn(async move {
            runtime
                .user_model_evidence_page(model, ModelScope::Project(project), None, 10, 16 * 1024)
                .await
        }))
        .unwrap()
        .unwrap();
        assert_eq!(evidence.episodes.len(), 1);
        assert_eq!(evidence.episodes[0].selection_or_correction(), "Keep");
    }

    #[test]
    fn routed_question_answer_and_replay_use_public_runtime_and_sqlite() {
        let root = std::env::temp_dir().join(format!("hull-answer-{}", uuid::Uuid::now_v7()));
        let mut host = RuntimeHost::start_at(root.clone()).unwrap();
        let data = super::super::test_support::create_host_project(&host);
        let project = data.project();
        let answer = create_routed_question(&data);
        let model = enable_project_learning(&data, project);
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
            block_on_without_tokio(data.load_inbox_count_excluding(vec![project], HashSet::new()))
                .result
                .unwrap(),
            1
        );
        let receipt = block_on_without_tokio(data.answer_decision(answer.clone())).unwrap();
        let replay = block_on_without_tokio(data.answer_decision(answer.clone())).unwrap();
        assert_eq!(receipt, replay);
        assert_manual_answer_was_learned(&data, project, model);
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
            block_on_without_tokio(data.load_inbox_count_excluding(vec![project], HashSet::new()))
                .result
                .unwrap(),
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
            .events
            .len(),
            0
        );
        assert_ne!(
            block_on_without_tokio(data.load_decision_notifications(vec![project], None))
                .unwrap()
                .notifications
                .len(),
            0
        );
        drop(data);
        host.shutdown_and_join();
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn snooze_exclusion_only_removes_decisions_still_waiting() {
        let root = std::env::temp_dir().join(format!("hull-snooze-count-{}", uuid::Uuid::now_v7()));
        let mut host = RuntimeHost::start_at(root.clone()).unwrap();
        let data = super::super::test_support::create_host_project(&host);
        let project = data.project();
        let snoozed = create_routed_question(&data);
        let remaining = create_routed_question(&data);
        let excluded = HashSet::from([snoozed.answer.decision]);

        assert_eq!(
            block_on_without_tokio(
                data.load_inbox_count_excluding(vec![project], excluded.clone())
            )
            .result
            .unwrap(),
            1
        );
        block_on_without_tokio(data.answer_decision(snoozed.clone())).unwrap();
        assert_eq!(
            block_on_without_tokio(data.load_inbox_count_excluding(vec![project], excluded))
                .result
                .unwrap(),
            1
        );
        assert_eq!(
            block_on_without_tokio(data.load_inbox_count_excluding(
                vec![project],
                HashSet::from([remaining.answer.decision]),
            ))
            .result
            .unwrap(),
            0
        );

        drop(data);
        host.shutdown_and_join();
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn real_sqlite_bridge_runs_without_tokio_on_ui_thread() {
        let root = std::env::temp_dir().join(format!("hull-decisions-{}", uuid::Uuid::now_v7()));
        let mut host = RuntimeHost::start_at(root.clone()).unwrap();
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
            block_on_without_tokio(
                data.load_inbox_count_excluding(projects.clone(), HashSet::new()),
            )
            .result
            .unwrap(),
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
            block_on_without_tokio(data.load_decision_notifications(projects.clone(), None))
                .unwrap()
                .notifications
                .len(),
            0
        );
        assert_eq!(
            block_on_without_tokio(data.load_decision_history(
                projects.clone(),
                data.project(),
                DecisionId::new(),
                None
            ))
            .unwrap()
            .events
            .len(),
            0
        );
        let (_, input) = crate::decisions::tests::fixture();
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
        let busy = block_on_without_tokio(data.load_inbox(
            request,
            projects.clone(),
            DecisionInboxFilter::WaitingOnYou,
            None,
        ));
        assert_eq!(busy.request, request);
        assert!(matches!(busy.result, Err(ProjectLoadError::Busy)));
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
