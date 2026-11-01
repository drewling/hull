use super::{DecisionId, DecisionOptionId, DecisionRevision};
use crate::{
    Actor, ArtifactRef, CommandId, Generation, ModelProposalPin, QueueItemId, Scope, SeatId,
    SourceRevision, TaskId, Timestamp,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionRequest {
    pub id: DecisionId,
    pub revision: DecisionRevision,
    pub scope: Scope,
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
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionOrigin {
    pub task: Option<TaskId>,
    pub obligation: Option<QueueItemId>,
    pub requester: SeatId,
    pub requester_generation: Generation,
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
    pub count: u32,
    pub items: Vec<BlockedWorkItem>,
    pub summary: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlockedWorkItem {
    pub task: Option<TaskId>,
    pub obligation: Option<QueueItemId>,
    pub scope: Scope,
    pub summary: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionOption {
    pub id: DecisionOptionId,
    pub response: DecisionResponseKind,
    pub label: String,
    pub constraints: Vec<DecisionConstraint>,
    pub action: Option<PinnedAction>,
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
    MaximumTextBytes(u32),
    MustPreserveScope(Scope),
    RequiresGeneration(Generation),
    RequiresExplicitConfirmation,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum DecisionValue {
    Text(String),
    Count(u32),
    Scope(Scope),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PinnedAction {
    pub artifact: ArtifactRef,
    pub source_revision: SourceRevision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PinnedProposal {
    pub artifact: ArtifactRef,
    pub source_revision: SourceRevision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionAnswer {
    pub decision: DecisionId,
    pub expected_revision: DecisionRevision,
    pub command: CommandId,
    pub actor: Actor,
    pub origin: AnswerOrigin,
    pub selected_option: DecisionOptionId,
    pub payload: DecisionResponsePayload,
    pub proposal: Option<PinnedProposal>,
    /// Exact user-model suggestion manually accepted, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_proposal: Option<ModelProposalPin>,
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
    #[error("approval option is missing its immutable action pin")]
    MissingActionPin,
    #[error("decision response payload does not match the option")]
    ResponseKindMismatch,
    #[error("decision response violates an option constraint")]
    ResponseConstraintViolation,
    #[error("decision revision is stale")]
    StaleRevision,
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
}

impl DecisionRequest {
    /// Checks structural invariants that do not require Store membership lookups.
    ///
    /// # Errors
    ///
    /// Returns a [`DecisionError`] when the request has invalid scope, routing, options, or state.
    pub fn validate(&self) -> Result<(), DecisionError> {
        if self.question.trim().is_empty() {
            return Err(DecisionError::EmptyQuestion);
        }
        if self.route.is_empty() {
            return Err(DecisionError::EmptyRoute);
        }
        if self.response_options.is_empty() {
            return Err(DecisionError::NoResponseOptions);
        }
        if u32::try_from(self.blocked.items.len())
            .map_or(true, |sample_count| self.blocked.count < sample_count)
        {
            return Err(DecisionError::MissingBlockedContext);
        }
        if self.question_kind == DecisionQuestionKind::ResolveBlock && self.blocked.count == 0 {
            return Err(DecisionError::MissingBlockedContext);
        }
        if self
            .blocked
            .items
            .iter()
            .any(|item| item.scope.project() != self.scope.project())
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
            if option.response == DecisionResponseKind::Approve && option.action.is_none() {
                return Err(DecisionError::MissingActionPin);
            }
        }
        Ok(())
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
    /// Returns a [`DecisionError`] when the request, option, payload, revision, or authority is invalid.
    pub fn validate_for(
        &self,
        request: &DecisionRequest,
        current_holder: Actor,
        current_generation: Option<Generation>,
    ) -> Result<(), DecisionError> {
        request.validate()?;
        if request.state != DecisionState::Open {
            return Err(DecisionError::AlreadyAnswered);
        }
        if self.decision != request.id {
            return Err(DecisionError::OptionNotAllowed);
        }
        if self.expected_revision != request.revision {
            return Err(DecisionError::StaleRevision);
        }
        if request.current_holder() != Some(current_holder) {
            return Err(DecisionError::NotCurrentHolder);
        }
        match self.origin {
            AnswerOrigin::Manual if self.actor != current_holder => {
                return Err(DecisionError::NotCurrentHolder);
            }
            AnswerOrigin::Automatic {
                delegating_authority,
            } if self.actor != Actor::System || delegating_authority != current_holder => {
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
            if !constraint_matches(constraint, &self.payload, current_generation, self.actor) {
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

fn constraint_matches(
    constraint: &DecisionConstraint,
    payload: &DecisionResponsePayload,
    current_generation: Option<Generation>,
    actor: Actor,
) -> bool {
    match constraint {
        DecisionConstraint::AllowedValues(allowed) => {
            payload_value(payload).is_some_and(|value| allowed.contains(&value))
        }
        DecisionConstraint::NonEmptyText => {
            payload_text(payload).is_some_and(|text| !text.trim().is_empty())
        }
        DecisionConstraint::MaximumTextBytes(maximum) => {
            payload_text(payload).is_some_and(|text| {
                usize::try_from(*maximum).is_ok_and(|maximum| text.len() <= maximum)
            })
        }
        DecisionConstraint::MustPreserveScope(scope) => {
            matches!(payload, DecisionResponsePayload::Choose { value: DecisionValue::Scope(value) } if value == scope)
        }
        DecisionConstraint::RequiresGeneration(generation) => {
            current_generation == Some(*generation)
        }
        DecisionConstraint::RequiresExplicitConfirmation => actor != Actor::System,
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
mod tests {
    
















}
