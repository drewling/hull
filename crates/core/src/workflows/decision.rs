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
    pub expected_revision: DecisionRevision,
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
    /// Returns a [`DecisionError`] when the request, option, payload, revision, or authority is invalid.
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
        if self.expected_revision != request.revision {
            return Err(DecisionError::StaleRevision);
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
mod tests {
    use super::*;

    fn request(holder: Actor, constraints: Vec<DecisionConstraint>) -> DecisionRequest {
        let project = crate::ProjectId::new();
        let scope = Scope::new(project, None, None).unwrap();
        DecisionRequest {
            id: DecisionId::new(),
            revision: DecisionRevision::FIRST,
            scope: DecisionScope::Project(scope),
            created_at: Timestamp::now(),
            origin: DecisionOrigin {
                task: None,
                requester: crate::SeatId::new(),
            },
            route: vec![DecisionRouteHop {
                holder,
                entered_at: Timestamp::now(),
                state: DecisionHopState::Current,
            }],
            current_hop: Some(0),
            state: DecisionState::Open,
            urgency: DecisionUrgency::Normal,
            blocked: BlockedWorkContext {
                items: Vec::new(),
                summary: String::new(),
            },
            question_kind: DecisionQuestionKind::Choose,
            question: "Select a safe option".to_owned(),
            response_options: vec![DecisionOption {
                id: DecisionOptionId::new(),
                response: DecisionResponseKind::Choose,
                label: "Continue".to_owned(),
                constraints,
            }],
            evidence: Vec::new(),
            proposal: None,
            review_links: Vec::new(),
        }
    }

    fn answer(request: &DecisionRequest, actor: Actor, origin: AnswerOrigin) -> DecisionAnswer {
        DecisionAnswer {
            decision: request.id,
            expected_revision: request.revision,
            command: CommandId::new(),
            actor,
            origin,
            selected_option: request.response_options[0].id,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("continue".to_owned()),
            },
            proposal: None,
            note: Some("explanatory only".to_owned()),
        }
    }

    #[test]
    fn host_decision_rejects_project_bound_work_and_file_references() {
        let mut decision = request(Actor::User, Vec::new());
        decision.scope = DecisionScope::Host;
        assert!(decision.validate().is_ok());

        decision.origin.task = Some(TaskId::new());
        assert_eq!(decision.validate(), Err(DecisionError::ScopeMismatch));
        decision.origin.task = None;
        decision.blocked.items.push(BlockedWorkItem {
            task: None,
            scope: Scope::of_project(ProjectId::new()),
            summary: "project work".into(),
        });
        assert_eq!(decision.validate(), Err(DecisionError::ScopeMismatch));
        decision.blocked.items.clear();
        decision.review_links.push(ReviewLink::ProjectFile {
            target: crate::ProjectRelativePath::new("file.txt").unwrap(),
            label: "file".into(),
        });
        assert_eq!(decision.validate(), Err(DecisionError::InvalidReviewLinks));
    }

    #[test]
    fn answer_requires_a_payload_matching_the_selected_option() {
        let holder = Actor::Seat(crate::SeatId::new());
        let request = request(holder, Vec::new());
        let mut answer = answer(&request, holder, AnswerOrigin::Manual);
        answer.payload = DecisionResponsePayload::Approve;

        assert_eq!(
            answer.validate_for(&request, holder),
            Err(DecisionError::ResponseKindMismatch)
        );
    }

    #[test]
    fn answer_checks_typed_constraints_and_current_holder() {
        let holder = Actor::Seat(crate::SeatId::new());
        let request = request(
            holder,
            vec![DecisionConstraint::AllowedValues(vec![
                DecisionValue::Text("stop".to_owned()),
            ])],
        );
        let answer = answer(&request, holder, AnswerOrigin::Manual);
        assert_eq!(
            answer.validate_for(&request, holder),
            Err(DecisionError::ResponseConstraintViolation)
        );

        let other = Actor::Seat(crate::SeatId::new());
        assert_eq!(
            answer.validate_for(&request, other),
            Err(DecisionError::NotCurrentHolder)
        );
    }

    #[test]
    fn local_user_can_answer_a_host_question_held_by_another_seat() {
        let holder = Actor::Seat(crate::SeatId::new());
        let mut request = request(holder, Vec::new());
        let user_answer = answer(&request, Actor::User, AnswerOrigin::Manual);
        assert_eq!(
            user_answer.validate_for(&request, holder),
            Err(DecisionError::NotCurrentHolder)
        );
        request.scope = DecisionScope::Host;
        assert!(user_answer.validate_for(&request, holder).is_ok());
        let other = Actor::Seat(crate::SeatId::new());
        let answer = answer(&request, other, AnswerOrigin::Manual);
        assert_eq!(
            answer.validate_for(&request, holder),
            Err(DecisionError::NotCurrentHolder)
        );
    }

    #[test]
    fn manual_answer_does_not_have_to_repeat_the_request_proposal_pin() {
        let holder = Actor::Seat(crate::SeatId::new());
        let mut request = request(holder, Vec::new());
        let artifact = ArtifactRef {
            path: crate::ProjectRelativePath::new("proposals/answer.md").unwrap(),
            content_hash: crate::ContentHash::sha256(b"suggested answer"),
            media_type: Some("text/markdown".to_owned()),
        };
        request.proposal = Some(PinnedProposal {
            source_revision: SourceRevision::new(
                artifact.path.clone(),
                artifact.content_hash.clone(),
            ),
            artifact,
        });

        let mut answer = answer(&request, holder, AnswerOrigin::Manual);
        assert!(answer.validate_for(&request, holder).is_ok());

        answer.proposal = Some(PinnedProposal {
            artifact: ArtifactRef {
                path: crate::ProjectRelativePath::new("proposals/other.md").unwrap(),
                content_hash: crate::ContentHash::sha256(b"other proposal"),
                media_type: Some("text/markdown".to_owned()),
            },
            source_revision: SourceRevision::new(
                crate::ProjectRelativePath::new("proposals/other.md").unwrap(),
                crate::ContentHash::sha256(b"other proposal"),
            ),
        });
        assert_eq!(
            answer.validate_for(&request, holder),
            Err(DecisionError::ProposalRevisionMismatch)
        );
    }

    #[test]
    fn request_response_options_match_question_kind() {
        let holder = Actor::Seat(crate::SeatId::new());
        let mut request = request(holder, Vec::new());
        request.question_kind = DecisionQuestionKind::ApproveAction;
        request.response_options[0].response = DecisionResponseKind::Approve;
        assert!(request.validate().is_ok());

        request.question_kind = DecisionQuestionKind::Choose;
        assert_eq!(
            request.validate(),
            Err(DecisionError::QuestionResponseMismatch)
        );
    }

    #[test]
    fn automatic_answer_accepts_user_delegation_for_seat_holder() {
        let holder = Actor::Seat(crate::SeatId::new());
        let request = request(holder, Vec::new());
        let mut answer = answer(
            &request,
            Actor::System,
            AnswerOrigin::Automatic {
                delegating_authority: holder,
            },
        );
        assert!(answer.validate_for(&request, holder).is_ok());
        answer.origin = AnswerOrigin::Automatic {
            delegating_authority: Actor::User,
        };
        assert!(answer.validate_for(&request, holder).is_ok());
        answer.origin = AnswerOrigin::Automatic {
            delegating_authority: Actor::System,
        };
        assert_eq!(
            answer.validate_for(&request, holder),
            Err(DecisionError::ActorNotAuthorized)
        );
    }

    #[test]
    fn invalid_request_error_does_not_echo_question_text() {
        let holder = Actor::Seat(crate::SeatId::new());
        let mut request = request(holder, Vec::new());
        request.question = "secret-value-should-not-appear".to_owned();
        request.response_options.clear();

        let error = request.validate().unwrap_err();
        assert_eq!(error, DecisionError::NoResponseOptions);
        assert!(!error.to_string().contains("secret-value-should-not-appear"));
    }

    #[test]
    fn review_links_require_safe_targets_and_exact_artifact_evidence() {
        let holder = Actor::Seat(crate::SeatId::new());
        let mut request = request(holder, Vec::new());
        let artifact = ArtifactRef {
            path: crate::ProjectRelativePath::new("build/report.txt").unwrap(),
            content_hash: crate::ContentHash::sha256(b"verified report"),
            media_type: Some("text/plain".to_owned()),
        };
        request.evidence.push(artifact.clone());
        request.review_links = vec![
            ReviewLink::Url {
                label: "Issue".to_owned(),
                target: "https://example.com/issues/42".to_owned(),
            },
            ReviewLink::ProjectFile {
                label: "Plan".to_owned(),
                target: crate::ProjectRelativePath::new("docs/plan.md").unwrap(),
            },
            ReviewLink::Artifact {
                label: "Build report".to_owned(),
                target: artifact.clone(),
            },
        ];
        assert!(request.validate().is_ok());

        let serialized = serde_json::to_value(&request.review_links).unwrap();
        assert_eq!(serialized[0]["kind"], "url");
        assert_eq!(serialized[1]["kind"], "project_file");
        assert_eq!(serialized[2]["kind"], "artifact");

        request.review_links[0] = ReviewLink::Url {
            label: "Unsafe URL".to_owned(),
            target: "javascript:alert(1)".to_owned(),
        };
        assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

        request.review_links[0] = ReviewLink::Url {
            label: "Issue".to_owned(),
            target: "https://example.com/issues/42".to_owned(),
        };
        let mut changed_artifact = artifact.clone();
        changed_artifact.content_hash = crate::ContentHash::sha256(b"changed report");
        request.review_links[2] = ReviewLink::Artifact {
            label: "Build report".to_owned(),
            target: changed_artifact,
        };
        assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

        let mut changed_artifact = artifact.clone();
        changed_artifact.path = crate::ProjectRelativePath::new("build/other-report.txt").unwrap();
        request.review_links[2] = ReviewLink::Artifact {
            label: "Build report".to_owned(),
            target: changed_artifact,
        };
        assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

        let mut changed_artifact = artifact.clone();
        changed_artifact.media_type = Some("application/pdf".to_owned());
        request.review_links[2] = ReviewLink::Artifact {
            label: "Build report".to_owned(),
            target: changed_artifact,
        };
        assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

        request.review_links[2] = ReviewLink::Artifact {
            label: "Build report".to_owned(),
            target: artifact.clone(),
        };
        request.evidence.push(artifact);
        assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));
    }

    #[test]
    fn review_links_reject_duplicates_credentials_and_unbounded_values() {
        let mut request = request(Actor::User, Vec::new());
        let issue = ReviewLink::Url {
            label: "Issue".to_owned(),
            target: "https://example.com/issues/42".to_owned(),
        };

        request.review_links = vec![issue.clone(), issue];
        assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

        request.review_links = (0..9)
            .map(|index| ReviewLink::Url {
                label: format!("Issue {index}"),
                target: format!("https://example.com/issues/{index}"),
            })
            .collect();
        assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

        request.review_links = vec![ReviewLink::Url {
            label: "x".repeat(129),
            target: "https://example.com/review".to_owned(),
        }];
        assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

        request.review_links = vec![ReviewLink::Url {
            label: "Credentials".to_owned(),
            target: "https://user@example.com/review".to_owned(),
        }];
        assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));

        request.review_links = vec![ReviewLink::Url {
            label: "Long target".to_owned(),
            target: format!("https://example.com/{}", "x".repeat(2_048)),
        }];
        assert_eq!(request.validate(), Err(DecisionError::InvalidReviewLinks));
    }

    #[test]
    fn review_links_are_required_in_serialized_decision_requests() {
        let request = request(Actor::User, Vec::new());
        let encoded = serde_json::to_value(&request).unwrap();
        assert_eq!(encoded["review_links"], serde_json::json!([]));

        let mut without_review_links = encoded;
        let removed = without_review_links
            .as_object_mut()
            .unwrap()
            .remove("review_links");
        assert!(removed.is_some());
        assert!(serde_json::from_value::<DecisionRequest>(without_review_links).is_err());
    }
}
