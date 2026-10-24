//! Inbox presentation state. Runtime remains the authority for every durable fact.
use hull_core::{Actor, CommandId, DecisionId, DecisionSnapshot, DecisionState};
use hull_store::{
    AnswerDecisionInput, DecisionInboxCursor, DecisionInboxFilter, DecisionInboxPage,
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AnswerRejection {
    QuestionChanged,
    QuestionUnavailable,
    NotAuthorized,
    BlockerChanged,
    InvalidAnswer,
}
impl AnswerRejection {
    pub fn message(self) -> &'static str {
        match self {
            Self::QuestionChanged => "The question changed",
            Self::QuestionUnavailable => "The question is no longer available",
            Self::NotAuthorized => "You are no longer the current answerer",
            Self::BlockerChanged => "The blocked work changed",
            Self::InvalidAnswer => "The answer does not match the question",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InboxStatus {
    Loading,
    Ready,
    Failed,
    Disconnected,
}

/// Count state shared with the sidebar. Unknown data is never rendered as zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InboxCountState {
    Loading,
    Ready(usize),
    Failed,
}

pub(crate) struct InboxState {
    pub filter: DecisionInboxFilter,
    pub rows: Vec<DecisionSnapshot>,
    pub selected: Option<DecisionId>,
    pub next: Option<DecisionInboxCursor>,
    pub status: InboxStatus,
    pub error: Option<String>,
    pub draft: String,
    pub pending_answer: Option<AnswerDecisionInput>,
    pub answer_status: Option<String>,
    pub answer_in_flight: bool,
    drafts: HashMap<DecisionId, String>,
    answer_statuses: HashMap<DecisionId, String>,
    request: CommandId,
    loading_since: Instant,
}
impl Default for InboxState {
    fn default() -> Self {
        Self {
            filter: DecisionInboxFilter::WaitingOnYou,
            rows: vec![],
            selected: None,
            next: None,
            status: InboxStatus::Loading,
            error: None,
            draft: String::new(),
            pending_answer: None,
            answer_status: None,
            answer_in_flight: false,
            drafts: HashMap::new(),
            answer_statuses: HashMap::new(),
            request: CommandId::new(),
            loading_since: Instant::now(),
        }
    }
}
impl InboxState {
    pub fn begin_load(&mut self, filter: DecisionInboxFilter) -> CommandId {
        self.filter = filter;
        self.request = CommandId::new();
        self.status = InboxStatus::Loading;
        self.error = None;
        self.loading_since = Instant::now();
        self.request
    }
    pub fn skeleton_visible(&self, now: Instant) -> bool {
        self.status == InboxStatus::Loading
            && now.saturating_duration_since(self.loading_since) >= Duration::from_millis(150)
    }
    pub fn select(&mut self, selected: Option<DecisionId>) -> bool {
        if self.answer_in_flight
            || selected.is_some_and(|id| !self.rows.iter().any(|r| r.request.id == id))
        {
            return false;
        }
        if self.selected == selected {
            return true;
        }
        if let Some(id) = self.selected {
            self.drafts.insert(id, std::mem::take(&mut self.draft));
            if let Some(status) = self.answer_status.take() {
                self.answer_statuses.insert(id, status);
            }
        }
        self.selected = selected;
        self.answer_status = selected.and_then(|id| self.answer_statuses.remove(&id));
        self.draft = selected
            .and_then(|id| self.drafts.remove(&id))
            .unwrap_or_default();
        true
    }
    pub fn finish_load(
        &mut self,
        request: CommandId,
        result: Result<DecisionInboxPage, String>,
        append: bool,
    ) -> bool {
        if request != self.request {
            return false;
        }
        match result {
            Ok(page) => {
                if !append {
                    self.rows.clear();
                }
                for row in page.decisions {
                    if let Some(old) = self
                        .rows
                        .iter_mut()
                        .find(|r| r.request.id == row.request.id)
                    {
                        *old = row;
                    } else {
                        self.rows.push(row);
                    }
                }
                let index = self
                    .selected
                    .and_then(|id| self.rows.iter().position(|r| r.request.id == id))
                    .unwrap_or(0);
                if !self
                    .rows
                    .iter()
                    .any(|r| Some(r.request.id) == self.selected)
                {
                    let next = self
                        .rows
                        .get(index.min(self.rows.len().saturating_sub(1)))
                        .map(|r| r.request.id);
                    // A refresh never transfers text to another question.
                    if !self.answer_in_flight {
                        self.select(next);
                    }
                }
                self.next = page.next;
                self.status = InboxStatus::Ready;
                self.error = None;
            }
            Err(error) => {
                self.status = InboxStatus::Failed;
                self.error = Some(error);
            }
        }
        true
    }
    pub fn selected(&self) -> Option<&DecisionSnapshot> {
        self.rows
            .iter()
            .find(|r| Some(r.request.id) == self.selected)
    }
    pub fn can_answer(&self) -> bool {
        self.status == InboxStatus::Ready
            && self.pending_answer.is_none()
            && self.filter == DecisionInboxFilter::WaitingOnYou
            && self.selected().is_some_and(|r| {
                r.request.state == DecisionState::Open
                    && r.request
                        .current_hop
                        .and_then(|n| usize::try_from(n).ok())
                        .and_then(|n| r.request.route.get(n))
                        .is_some_and(|h| h.holder == Actor::User)
            })
    }
    pub fn empty_message(&self) -> &'static str {
        match self.filter {
            DecisionInboxFilter::WaitingOnYou => "Nothing waiting on you",
            DecisionInboxFilter::InProgressElsewhere => "Nothing in progress elsewhere",
            DecisionInboxFilter::Answered => "No answered decisions yet",
        }
    }
    pub fn begin_answer(&mut self, input: AnswerDecisionInput) -> bool {
        if !self.can_answer() || self.selected != Some(input.answer.decision) {
            return false;
        }
        if self
            .selected()
            .is_none_or(|r| r.request.revision != input.answer.expected_revision)
        {
            self.answer_status =
                Some("This question changed while you were answering. Your draft is kept.".into());
            return false;
        }
        let Some(snapshot) = self.selected() else {
            return false;
        };
        if input.answer.actor != Actor::User
            || input.answer.origin != hull_core::AnswerOrigin::Manual
            || input
                .answer
                .validate_for(&snapshot.request, Actor::User, None)
                .is_err()
        {
            self.answer_status =
                Some("This answer no longer matches the question. Your draft is kept.".into());
            return false;
        }
        self.pending_answer = Some(input);
        self.answer_in_flight = true;
        self.answer_status = Some("Saving your answer…".into());
        true
    }
    pub fn can_retry_answer(&self) -> bool {
        !self.answer_in_flight
            && self.status != InboxStatus::Disconnected
            && self
                .pending_answer
                .as_ref()
                .is_some_and(|input| self.selected == Some(input.answer.decision))
    }
    pub fn retry_answer(&mut self) -> Option<AnswerDecisionInput> {
        if !self.can_retry_answer() {
            return None;
        }
        let input = self.pending_answer.clone()?;
        self.answer_in_flight = true;
        self.answer_status = Some("Saving your answer…".into());
        Some(input)
    }
    /// Complete only a definitive Runtime rejection that guarantees no answer was committed.
    /// Transport failures and unknown outcomes must use `finish_answer` and exact-command retry.
    pub fn finish_rejected_answer(&mut self, command: CommandId, reason: AnswerRejection) -> bool {
        if self
            .pending_answer
            .as_ref()
            .is_none_or(|input| input.answer.command != command)
        {
            return false;
        }
        self.pending_answer = None;
        self.answer_in_flight = false;
        self.status = InboxStatus::Loading;
        self.loading_since = Instant::now();
        self.answer_status = Some(format!(
            "Answer rejected: {}. Refresh the question before trying again. Your draft is kept.",
            reason.message()
        ));
        true
    }

    pub fn finish_answer(&mut self, command: CommandId, result: Result<(), String>) -> bool {
        if self
            .pending_answer
            .as_ref()
            .is_none_or(|i| i.answer.command != command)
        {
            return false;
        }
        self.answer_in_flight = false;
        match result {
            Ok(()) => {
                let id = self
                    .pending_answer
                    .take()
                    .expect("matching pending answer")
                    .answer
                    .decision;
                self.drafts.remove(&id);
                if self.selected == Some(id) {
                    self.draft.clear();
                }
                self.status = InboxStatus::Loading;
                self.answer_status = Some("Answer recorded · not delivered yet".into());
            }
            Err(error) => {
                self.answer_status = Some(format!(
                    "Couldn't save your answer: {error}. Your draft is kept."
                ));
            }
        }
        true
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hull_core::*;
    #[test]
    fn switching_questions_clears_the_previous_answer_status() {
        let (first, _) = fixture();
        let (second, _) = fixture();
        let first_id = first.request.id;
        let mut state = InboxState {
            selected: Some(first_id),
            answer_status: Some("Answer recorded · not delivered yet".into()),
            rows: vec![first, second.clone()],
            ..InboxState::default()
        };
        assert!(state.select(Some(second.request.id)));
        assert!(state.answer_status.is_none());
        assert!(state.select(Some(first_id)));
        assert_eq!(
            state.answer_status.as_deref(),
            Some("Answer recorded · not delivered yet")
        );
    }

    #[test]
    fn another_question_cannot_retry_the_pending_answer() {
        let (first, input) = fixture();
        let (second, _) = fixture();
        let first_id = first.request.id;
        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        state.finish_load(load, Ok(page(vec![first, second.clone()])), false);
        assert!(state.begin_answer(input.clone()));
        assert!(state.finish_answer(input.answer.command, Err("unknown outcome".into())));
        assert!(state.select(Some(second.request.id)));
        assert!(state.retry_answer().is_none());
        assert_eq!(
            state.pending_answer.as_ref().unwrap().answer.command,
            input.answer.command
        );
        assert!(state.select(Some(first_id)));
        assert!(
            state
                .answer_status
                .as_ref()
                .unwrap()
                .contains("unknown outcome")
        );
        assert_eq!(
            state.retry_answer().unwrap().answer.command,
            input.answer.command
        );
    }

    pub(crate) fn fixture() -> (DecisionSnapshot, AnswerDecisionInput) {
        let now = Timestamp::now();
        let id = DecisionId::new();
        let option = DecisionOptionId::new();
        let snapshot = DecisionSnapshot {
            request: DecisionRequest {
                id,
                revision: DecisionRevision::FIRST,
                scope: Scope::new(ProjectId::new(), None, None).unwrap(),
                created_at: now,
                origin: DecisionOrigin {
                    task: None,
                    obligation: None,
                    requester: SeatId::new(),
                    requester_generation: Generation::FIRST,
                },
                route: vec![DecisionRouteHop {
                    holder: Actor::User,
                    entered_at: now,
                    state: DecisionHopState::Current,
                }],
                current_hop: Some(0),
                state: DecisionState::Open,
                urgency: DecisionUrgency::Normal,
                blocked: BlockedWorkContext {
                    count: 0,
                    items: vec![],
                    summary: String::new(),
                },
                question_kind: DecisionQuestionKind::Choose,
                question: "Choose a route".into(),
                response_options: vec![DecisionOption {
                    id: option,
                    response: DecisionResponseKind::Choose,
                    label: "Keep".into(),
                    constraints: vec![],
                    action: None,
                }],
                evidence: vec![],
                proposal: None,
            },
            blocker_pin: None,
        };
        let input = AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: id,
                expected_revision: DecisionRevision::FIRST,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: option,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("keep".into()),
                },
                proposal: None,
                note: None,
            },
            fence: None,
            continuation_wake: None,
        };
        (snapshot, input)
    }
    fn page(decisions: Vec<DecisionSnapshot>) -> DecisionInboxPage {
        DecisionInboxPage {
            decisions,
            high_water: EventCursor::ZERO,
            next: None,
        }
    }
    #[test]
    fn stale_results_and_loading_delay() {
        let mut s = InboxState::default();
        let old = s.begin_load(DecisionInboxFilter::WaitingOnYou);
        let current = s.begin_load(DecisionInboxFilter::Answered);
        assert!(!s.finish_load(old, Ok(page(vec![])), false));
        assert!(!s.finish_load(old, Err("stale".into()), false));
        assert!(!s.skeleton_visible(s.loading_since + Duration::from_millis(149)));
        assert!(s.skeleton_visible(s.loading_since + Duration::from_millis(150)));
        assert!(s.finish_load(current, Ok(page(vec![])), false));
        assert_eq!(s.empty_message(), "No answered decisions yet");
        assert!(!s.can_answer());
    }
    #[test]
    fn failure_keeps_exact_retry_success_waits_for_refresh() {
        let (snapshot, input) = fixture();
        let mut s = InboxState::default();
        let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
        s.finish_load(request, Ok(page(vec![snapshot])), false);
        s.draft = "Keep my draft".into();
        assert!(s.begin_answer(input.clone()));
        assert!(s.retry_answer().is_none());
        assert!(!s.finish_answer(CommandId::new(), Ok(())));
        assert!(s.finish_answer(input.answer.command, Err("offline".into())));
        assert_eq!(s.draft, "Keep my draft");
        assert!(s.answer_status.as_ref().unwrap().contains("draft is kept"));
        let retry = s.retry_answer().unwrap();
        assert_eq!(retry.answer.command, input.answer.command);
        assert!(s.finish_answer(retry.answer.command, Ok(())));
        assert!(!s.can_answer());
        assert_eq!(s.draft, "");
        assert_eq!(
            s.answer_status.as_deref(),
            Some("Answer recorded · not delivered yet")
        );
        s.status = InboxStatus::Disconnected;
        assert!(!s.can_answer());
    }

    #[test]
    fn definitive_rejection_releases_pending_answer_but_requires_fresh_question() {
        let (snapshot, input) = fixture();
        let mut s = InboxState::default();
        let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
        s.finish_load(request, Ok(page(vec![snapshot.clone()])), false);
        s.draft = "Keep this draft".into();
        assert!(s.begin_answer(input.clone()));
        assert!(!s.finish_rejected_answer(CommandId::new(), AnswerRejection::QuestionChanged));
        assert!(s.answer_in_flight);
        assert!(s.finish_rejected_answer(input.answer.command, AnswerRejection::QuestionChanged));
        assert!(s.pending_answer.is_none());
        assert!(!s.answer_in_flight);
        assert!(s.retry_answer().is_none());
        assert!(!s.can_answer());
        assert_eq!(s.draft, "Keep this draft");
        assert!(!s.finish_answer(input.answer.command, Ok(())));
        let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
        s.finish_load(request, Ok(page(vec![snapshot])), false);
        let mut corrected = input;
        corrected.answer.command = CommandId::new();
        assert!(s.begin_answer(corrected));
    }

    #[test]
    fn stale_or_wrong_payload_keeps_draft_without_dispatching() {
        let (snapshot, input) = fixture();
        let mut s = InboxState::default();
        let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
        s.finish_load(request, Ok(page(vec![snapshot])), false);
        s.draft = "Do not lose this".into();
        let mut stale = input.clone();
        stale.answer.expected_revision = DecisionRevision::new(2).unwrap();
        assert!(!s.begin_answer(stale));
        assert!(s.pending_answer.is_none());
        let mut wrong = input;
        wrong.answer.payload = DecisionResponsePayload::Approve;
        assert!(!s.begin_answer(wrong));
        assert!(s.pending_answer.is_none());
        assert_eq!(s.draft, "Do not lose this");
    }
    #[test]
    fn selection_and_refresh_never_transfer_drafts_between_questions() {
        let (one, _) = fixture();
        let (two, _) = fixture();
        let a = one.request.id;
        let b = two.request.id;
        let mut s = InboxState::default();
        let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
        s.finish_load(request, Ok(page(vec![one, two.clone()])), false);
        s.draft = "for a".into();
        assert!(s.select(Some(b)));
        assert_eq!(s.draft, "");
        s.draft = "for b".into();
        assert!(s.select(Some(a)));
        assert_eq!(s.draft, "for a");
        let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
        s.finish_load(request, Ok(page(vec![two])), false);
        assert_eq!(s.selected, Some(b));
        assert_eq!(s.draft, "for b");
        let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
        s.finish_load(request, Err("disconnected".into()), false);
        assert_eq!(s.draft, "for b");
        assert!(!s.can_answer());
    }
}
