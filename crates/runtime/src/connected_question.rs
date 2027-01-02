//! One trusted in-process client, one question. No transport or persistent device identity.
use crate::{Runtime, RuntimeError};
use hull_core::{
    Actor, AnswerDecisionInput, AnswerOrigin, CommandId, DecisionAnswer, DecisionBlockerPin,
    DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin, DecisionResponsePayload,
    DecisionRevision, DecisionState, ProjectId,
};
use hull_store::{DecisionErrorKind, DecisionReadScope, QuestionPin, StoreError};
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum QuestionAccess {
    Read,
    Control,
}

/// The client never receives a Runtime, local paths, review links or evidence handles.
#[derive(Clone)]
pub struct SharedQuestion {
    pub project: ProjectId,
    pub decision: DecisionId,
    pub command: CommandId,
    pub revision: DecisionRevision,
    pub origin: DecisionOrigin,
    pub blocker: Option<DecisionBlockerPin>,
    pub question: String,
    pub options: Vec<DecisionOption>,
    pub state: DecisionState,
    pub answer: Option<DecisionAnswer>,
    pub continuation_stop: Option<hull_core::ContinuationStop>,
}

/// Host-issued capability. Clones share both the command ID and revocation.
#[derive(Clone)]
pub struct QuestionClient {
    runtime: Runtime,
    project: ProjectId,
    decision: DecisionId,
    command: CommandId,
    access: Arc<RwLock<Option<QuestionAccess>>>,
}

impl Runtime {
    /// Only the trusted host may grant access. There is deliberately no tool or listener.
    #[must_use]
    pub fn share_question(
        &self,
        project: ProjectId,
        decision: DecisionId,
        access: QuestionAccess,
    ) -> QuestionClient {
        QuestionClient {
            runtime: self.clone(),
            project,
            decision,
            command: CommandId::new(),
            access: Arc::new(RwLock::new(Some(access))),
        }
    }
}

impl QuestionClient {
    /// Drain any admitted operation before revocation returns. No lock crosses an await.
    pub async fn revoke(&self) {
        *self.access.write().await = None;
    }

    /// Read the current question or reconcile a lost reply by comparing the accepted command.
    ///
    /// # Errors
    /// Refuses revoked or foreign questions and those that require local review.
    pub async fn read(&self) -> Result<SharedQuestion, RuntimeError> {
        let (project, decision, command) = (self.project, self.decision, self.command);
        let access = self.access.clone();
        self.runtime
            .store_call(move |store| {
                let grant = access.blocking_read();
                if grant.is_none() {
                    return Err(StoreError::Decision(DecisionErrorKind::NotAuthorized));
                }
                let record = store.get_decision(
                    DecisionReadScope::new(&[project], false, Some(project)),
                    decision,
                )?;
                let request = record.snapshot.request;
                if request.proposal.is_some()
                    || !request.review_links.is_empty()
                    || !request.evidence.is_empty()
                {
                    return Err(StoreError::Decision(DecisionErrorKind::NotAuthorized));
                }
                Ok(SharedQuestion {
                    project,
                    decision,
                    command,
                    revision: request.revision,
                    origin: request.origin,
                    blocker: record.snapshot.blocker_pin,
                    question: request.question,
                    options: request.response_options,
                    state: request.state,
                    answer: record.answer,
                    continuation_stop: record.continuation_stop,
                })
            })
            .await
    }

    /// Accept a fixed choice or a blocked task's answer. Receipt confirms recording, not delivery.
    ///
    /// # Errors
    /// Rejects changed scope, stale questions, conflicting retries and invalid payloads.
    pub async fn answer(
        &self,
        question: &SharedQuestion,
        option: DecisionOptionId,
        payload: DecisionResponsePayload,
    ) -> Result<DecisionAnswer, RuntimeError> {
        let _operation = self.runtime.begin_public_operation()?;
        let (project, decision, command) = (self.project, self.decision, self.command);
        if (question.project, question.decision, question.command) != (project, decision, command) {
            return Err(RuntimeError::from_store(StoreError::Decision(
                DecisionErrorKind::NotAuthorized,
            )));
        }
        let pin = QuestionPin {
            project,
            revision: question.revision,
            origin: question.origin,
            blocker: question.blocker,
        };
        let answer = DecisionAnswer {
            decision,
            command,
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: option,
            payload,
            proposal: None,
            note: None,
        };
        let access = self.access.clone();
        self.runtime
            .store_change(Some(project), Some(decision), move |store| {
                // Keep authorization with the tracked worker even if the client drops the waiter.
                let grant = access.blocking_read();
                if *grant != Some(QuestionAccess::Control) {
                    return Err(StoreError::Decision(DecisionErrorKind::NotAuthorized));
                }
                store.answer_pinned_question(
                    pin,
                    AnswerDecisionInput {
                        answer: answer.clone(),
                        owner: None,
                    },
                )?;
                Ok(answer)
            })
            .await
    }
}
