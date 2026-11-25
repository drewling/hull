use super::{DecisionId, DecisionOptionId, DecisionRevision};
use crate::{
    Actor, ArtifactRef, AttemptId, CommandId, MessageId, ProjectId, RunId, Scope, SeatId,
    SourceRevision, TaskId, Timestamp, ToolCallId,
};
use serde::{Deserialize, Serialize};

mod review_link;
pub use review_link::ReviewLink;

/// Explicit authority boundary for an Inbox decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "scope", rename_all = "snake_case")]
pub enum DecisionScope {
    Host,
    Project(Scope),
}

impl DecisionScope {
    #[must_use]
    pub const fn project(&self) -> Option<ProjectId> {
        match self {
            Self::Host => None,
            Self::Project(scope) => Some(scope.project()),
        }
    }
}

/// The run or exact durable assistant proposal that created a decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionSource {
    Run {
        run: RunId,
        attempt: AttemptId,
    },
    ToolCall {
        run: RunId,
        attempt: AttemptId,
        assistant_message: MessageId,
        call: ToolCallId,
    },
}

impl DecisionSource {
    #[must_use]
    pub const fn run(self) -> RunId {
        match self {
            Self::Run { run, .. } | Self::ToolCall { run, .. } => run,
        }
    }

    #[must_use]
    pub const fn attempt(self) -> AttemptId {
        match self {
            Self::Run { attempt, .. } | Self::ToolCall { attempt, .. } => attempt,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionRequest {
    pub id: DecisionId,
    pub revision: DecisionRevision,
    pub scope: DecisionScope,
    pub created_at: Timestamp,
    pub origin: DecisionOrigin,
    pub route: Vec<DecisionRouteHop>,
    pub current_hop: Option<u32>,
    pub state: DecisionState,
    pub urgency: DecisionUrgency,
    pub blocked: BlockedWorkContext,
    pub question_kind: DecisionQuestionKind,
    pub question: String,
    pub response_options: Vec<DecisionOption>,
    pub evidence: Vec<ArtifactRef>,
    pub proposal: Option<PinnedProposal>,
    /// Ordered links for explicit review.
    pub review_links: Vec<ReviewLink>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionOrigin {
    pub task: Option<TaskId>,
    pub requester: SeatId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionRouteHop {
    pub holder: Actor,
    pub entered_at: Timestamp,
    pub state: DecisionHopState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionHopState {
    Waiting,
    Current,
    Answered,
    Superseded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionState {
    Open,
    Answered,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionUrgency {
    Normal,
    Urgent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionQuestionKind {
    Choose,
    ApproveAction,
    ResolveBlock,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlockedWorkContext {
    pub items: Vec<BlockedWorkItem>,
    pub summary: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlockedWorkItem {
    pub task: Option<TaskId>,
    pub scope: Scope,
    pub summary: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionOption {
    pub id: DecisionOptionId,
    pub response: DecisionResponseKind,
    pub label: String,
    pub constraints: Vec<DecisionConstraint>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionResponseKind {
    Choose,
    Approve,
    Reject,
    Defer,
    ResolveBlock,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum DecisionConstraint {
    AllowedValues(Vec<DecisionValue>),
    NonEmptyText,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum DecisionValue {
    Text(String),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PinnedProposal {
    pub artifact: ArtifactRef,
    pub source_revision: SourceRevision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionAnswer {
    pub decision: DecisionId,
    pub command: CommandId,
    pub actor: Actor,
    pub origin: AnswerOrigin,
    pub selected_option: DecisionOptionId,
    pub payload: DecisionResponsePayload,
    pub proposal: Option<PinnedProposal>,
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnswerOrigin {
    Manual,
    Automatic { delegating_authority: Actor },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum DecisionResponsePayload {
    Choose { value: DecisionValue },
    Approve,
    Reject { reason: Option<String> },
    Defer { until: Option<Timestamp> },
    ResolveBlock { answer: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum DecisionError {
    #[error("decision question must not be empty")]
    EmptyQuestion,
    #[error("decision route must not be empty")]
    EmptyRoute,
    #[error("decision current hop is invalid")]
    InvalidCurrentHop,
    #[error("decision blocked-work context is required")]
    MissingBlockedContext,
    #[error("decision must provide a response option")]
    NoResponseOptions,
    #[error("decision option IDs must be unique")]
    DuplicateOptionId,
    #[error("decision option label must not be empty")]
    EmptyOptionLabel,
    #[error("decision options do not match the question kind")]
    QuestionResponseMismatch,
    #[error("decision response payload does not match the option")]
    ResponseKindMismatch,
    #[error("decision response violates an option constraint")]
    ResponseConstraintViolation,
    #[error("answer actor is not the current holder")]
    NotCurrentHolder,
    #[error("answer actor or delegated authority is not authorized")]
    ActorNotAuthorized,
    #[error("selected option is not allowed")]
    OptionNotAllowed,
    #[error("pinned proposal does not match the request revision")]
    ProposalRevisionMismatch,
    #[error("decision has already been answered")]
    AlreadyAnswered,
    #[error("decision scope does not match blocked work")]
    ScopeMismatch,
    #[error("decision review links are invalid")]
    InvalidReviewLinks,
}

impl DecisionRequest {
    /// Checks structural invariants that do not require Store membership lookups.
    ///
    /// # Errors
    ///
    /// Returns a [`DecisionError`] when the request has invalid scope, routing, options, or state.
    pub fn validate(&self) -> Result<(), DecisionError> {
        if matches!(self.scope, DecisionScope::Host) && self.origin.task.is_some() {
            return Err(DecisionError::ScopeMismatch);
        }
        if self.question.trim().is_empty() {
            return Err(DecisionError::EmptyQuestion);
        }
        if self.route.is_empty() {
            return Err(DecisionError::EmptyRoute);
        }
        if self.response_options.is_empty() {
            return Err(DecisionError::NoResponseOptions);
        }
        if self.question_kind == DecisionQuestionKind::ResolveBlock && self.blocked.items.is_empty()
        {
            return Err(DecisionError::MissingBlockedContext);
        }
        if self
            .blocked
            .items
            .iter()
            .any(|item| Some(item.scope.project()) != self.scope.project())
        {
            return Err(DecisionError::ScopeMismatch);
        }

        let current_hops: Vec<_> = self
            .route
            .iter()
            .enumerate()
            .filter(|(_, hop)| hop.state == DecisionHopState::Current)
            .map(|(index, _)| index)
            .collect();
        match (self.state, self.current_hop, current_hops.as_slice()) {
            (DecisionState::Open, Some(index), [current])
                if usize::try_from(index).ok() == Some(*current) => {}
            (DecisionState::Open, _, _) => return Err(DecisionError::InvalidCurrentHop),
            (_, None, []) => {}
            _ => return Err(DecisionError::InvalidCurrentHop),
        }

        for (index, option) in self.response_options.iter().enumerate() {
            if option.label.trim().is_empty() {
                return Err(DecisionError::EmptyOptionLabel);
            }
            if self.response_options[..index]
                .iter()
                .any(|prior| prior.id == option.id)
            {
                return Err(DecisionError::DuplicateOptionId);
            }
            let response_allowed = match self.question_kind {
                DecisionQuestionKind::Choose => matches!(
                    option.response,
                    DecisionResponseKind::Choose | DecisionResponseKind::Defer
                ),
                DecisionQuestionKind::ApproveAction => matches!(
                    option.response,
                    DecisionResponseKind::Approve
                        | DecisionResponseKind::Reject
                        | DecisionResponseKind::Defer
                ),
                DecisionQuestionKind::ResolveBlock => matches!(
                    option.response,
                    DecisionResponseKind::ResolveBlock | DecisionResponseKind::Defer
                ),
            };
            if !response_allowed {
                return Err(DecisionError::QuestionResponseMismatch);
            }
        }
        self.validate_review_links()?;
        Ok(())
    }

    fn validate_review_links(&self) -> Result<(), DecisionError> {
        if matches!(self.scope, DecisionScope::Host)
            && self
                .review_links
                .iter()
                .any(|link| matches!(link, ReviewLink::ProjectFile { .. }))
        {
            return Err(DecisionError::InvalidReviewLinks);
        }
        review_link::validate(&self.review_links, &self.evidence)
    }

    #[must_use]
    pub fn current_holder(&self) -> Option<Actor> {
        self.current_hop
            .and_then(|index| self.route.get(index as usize))
            .filter(|hop| hop.state == DecisionHopState::Current)
            .map(|hop| hop.holder)
    }
}

impl DecisionAnswer {
    /// Validates option, typed payload, and current-holder authority before Store admission.
    ///
    /// # Errors
    ///
    /// Returns a [`DecisionError`] when the request, option, payload, or authority is invalid.
    pub fn validate_for(
        &self,
        request: &DecisionRequest,
        current_holder: Actor,
    ) -> Result<(), DecisionError> {
        request.validate()?;
        if request.state != DecisionState::Open {
            return Err(DecisionError::AlreadyAnswered);
        }
        if self.decision != request.id {
            return Err(DecisionError::OptionNotAllowed);
        }
        if request.current_holder() != Some(current_holder) {
            return Err(DecisionError::NotCurrentHolder);
        }
        match self.origin {
            AnswerOrigin::Manual
                if self.actor != current_holder
                    && !(self.actor == Actor::User && request.scope == DecisionScope::Host) =>
            {
                return Err(DecisionError::NotCurrentHolder);
            }
            AnswerOrigin::Automatic {
                delegating_authority,
            } if self.actor != Actor::System
                || (delegating_authority != current_holder
                    && delegating_authority != Actor::User) =>
            {
                return Err(DecisionError::ActorNotAuthorized);
            }
            _ => {}
        }
        if self
            .proposal
            .as_ref()
            .is_some_and(|proposal| request.proposal.as_ref() != Some(proposal))
        {
            return Err(DecisionError::ProposalRevisionMismatch);
        }
        let option = request
            .response_options
            .iter()
            .find(|option| option.id == self.selected_option)
            .ok_or(DecisionError::OptionNotAllowed)?;
        if !payload_matches(option.response, &self.payload) {
            return Err(DecisionError::ResponseKindMismatch);
        }
        for constraint in &option.constraints {
            if !constraint_matches(constraint, &self.payload) {
                return Err(DecisionError::ResponseConstraintViolation);
            }
        }
        Ok(())
    }
}

fn payload_matches(kind: DecisionResponseKind, payload: &DecisionResponsePayload) -> bool {
    matches!(
        (kind, payload),
        (
            DecisionResponseKind::Choose,
            DecisionResponsePayload::Choose { .. }
        ) | (
            DecisionResponseKind::Approve,
            DecisionResponsePayload::Approve
        ) | (
            DecisionResponseKind::Reject,
            DecisionResponsePayload::Reject { .. }
        ) | (
            DecisionResponseKind::Defer,
            DecisionResponsePayload::Defer { .. }
        ) | (
            DecisionResponseKind::ResolveBlock,
            DecisionResponsePayload::ResolveBlock { .. }
        )
    )
}

fn constraint_matches(constraint: &DecisionConstraint, payload: &DecisionResponsePayload) -> bool {
    match constraint {
        DecisionConstraint::AllowedValues(allowed) => {
            payload_value(payload).is_some_and(|value| allowed.contains(&value))
        }
        DecisionConstraint::NonEmptyText => {
            payload_text(payload).is_some_and(|text| !text.trim().is_empty())
        }
    }
}

fn payload_value(payload: &DecisionResponsePayload) -> Option<DecisionValue> {
    match payload {
        DecisionResponsePayload::Choose { value } => Some(value.clone()),
        DecisionResponsePayload::ResolveBlock { answer } => {
            Some(DecisionValue::Text(answer.clone()))
        }
        _ => None,
    }
}

fn payload_text(payload: &DecisionResponsePayload) -> Option<&str> {
    match payload {
        DecisionResponsePayload::Choose {
            value: DecisionValue::Text(text),
        }
        | DecisionResponsePayload::ResolveBlock { answer: text }
        | DecisionResponsePayload::Reject { reason: Some(text) } => Some(text),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
