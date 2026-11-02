//! Inbox presentation state. Runtime remains the authority for every durable fact.
use hull_core::{
    Actor, CommandId, DecisionConstraint, DecisionId, DecisionOption, DecisionResponseKind,
    DecisionResponsePayload, DecisionSnapshot, DecisionState, DecisionValue, ProjectId, SeatId,
};
use hull_runtime::{
    AnswerDecisionInput, DecisionInboxCursor, DecisionInboxFilter, DecisionInboxPage,
};
use std::{
    collections::{HashMap, HashSet},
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
    direct_detail_id: Option<DecisionId>,
    direct_detail: Option<DecisionSnapshot>,
    pub next: Option<DecisionInboxCursor>,
    pub status: InboxStatus,
    pub error: Option<String>,
    pub draft: String,
    pub pending_answer: Option<AnswerDecisionInput>,
    pending_answer_receipt: Option<String>,
    pub answer_status: Option<String>,
    pub answer_confirmation: Option<String>,
    pub answer_in_flight: bool,
    pub answer_retry_in_flight: bool,
    pub inbox_count: InboxCountState,
    pub project_names: HashMap<ProjectId, String>,
    pub seat_names: HashMap<(ProjectId, SeatId), String>,
    pub authorized_projects: Vec<ProjectId>,
    pub snoozed: HashSet<DecisionId>,
    reconciling: Option<(DecisionId, CommandId)>,
    preserve_selected_load: Option<(DecisionId, CommandId)>,
    reconciliation_unknown: HashSet<DecisionId>,
    selection_after_removal: Option<usize>,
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
            direct_detail_id: None,
            direct_detail: None,
            next: None,
            status: InboxStatus::Loading,
            error: None,
            draft: String::new(),
            pending_answer: None,
            pending_answer_receipt: None,
            answer_status: None,
            answer_confirmation: None,
            answer_in_flight: false,
            answer_retry_in_flight: false,
            inbox_count: InboxCountState::Loading,
            project_names: HashMap::new(),
            seat_names: HashMap::new(),
            authorized_projects: Vec::new(),
            snoozed: HashSet::new(),
            reconciling: None,
            preserve_selected_load: None,
            reconciliation_unknown: HashSet::new(),
            selection_after_removal: None,
            drafts: HashMap::new(),
            answer_statuses: HashMap::new(),
            request: CommandId::new(),
            loading_since: Instant::now(),
        }
    }
}
impl InboxState {
    pub fn change_filter(&mut self, filter: DecisionInboxFilter) {
        self.filter = filter;
        self.answer_confirmation = None;
    }

    pub fn clear_for_project_scope_change(&mut self) {
        if let Some(id) = self.selected {
            self.drafts.insert(id, std::mem::take(&mut self.draft));
            if let Some(status) = self.answer_status.take() {
                self.answer_statuses.insert(id, status);
            }
        }
        self.rows.clear();
        self.selected = None;
        self.direct_detail_id = None;
        self.direct_detail = None;
        self.next = None;
        self.status = InboxStatus::Loading;
        self.error = None;
        self.answer_status = None;
        self.answer_confirmation = None;
        self.inbox_count = InboxCountState::Loading;
        self.project_names.clear();
        self.seat_names.clear();
        self.reconciling = None;
        self.preserve_selected_load = None;
        self.reconciliation_unknown.clear();
        self.selection_after_removal = None;
    }

    pub fn begin_load(&mut self, filter: DecisionInboxFilter) -> CommandId {
        self.filter = filter;
        self.request = CommandId::new();
        self.preserve_selected_load = self
            .reconciling
            .map(|(decision, _)| (decision, self.request));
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
        self.select_internal(selected, true)
    }

    fn select_internal(&mut self, selected: Option<DecisionId>, clear_confirmation: bool) -> bool {
        if self.answer_in_flight
            || selected.is_some_and(|id| {
                self.direct_detail_id != Some(id) && !self.rows.iter().any(|r| r.request.id == id)
            })
        {
            return false;
        }
        if clear_confirmation {
            self.answer_confirmation = None;
        }
        if self.selected == selected {
            if selected.is_some_and(|id| {
                self.direct_detail_id == Some(id)
                    && self.rows.iter().any(|row| row.request.id == id)
            }) {
                self.direct_detail_id = None;
                self.direct_detail = None;
            }
            return true;
        }
        if selected != self.direct_detail_id {
            self.direct_detail_id = None;
            self.direct_detail = None;
        }
        self.preserve_selected_load = None;
        self.reconciling = None;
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
        let preserve_selected = self
            .selected
            .filter(|id| self.preserve_selected_load == Some((*id, request)));
        self.preserve_selected_load = None;
        match result {
            Ok(page) => {
                let retained_selected = preserve_selected
                    .and_then(|id| self.rows.iter().find(|row| row.request.id == id).cloned());
                if !append {
                    self.rows.clear();
                }
                for row in page.decisions {
                    if preserve_selected == Some(row.request.id) {
                        continue;
                    }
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
                if let Some(retained) = retained_selected
                    && !self
                        .rows
                        .iter()
                        .any(|row| row.request.id == retained.request.id)
                {
                    self.rows.push(retained);
                }
                if !self
                    .rows
                    .iter()
                    .any(|r| Some(r.request.id) == self.selected)
                    && !self.selected_is_direct_detail()
                {
                    let visible = self.ordered_visible_ids();
                    let next = if visible.is_empty() {
                        None
                    } else {
                        let index = self
                            .selection_after_removal
                            .take()
                            .unwrap_or_default()
                            .min(visible.len() - 1);
                        visible.get(index).copied()
                    };
                    // A refresh never transfers text to another question.
                    if !self.answer_in_flight {
                        self.select_internal(next, false);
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
        if self.selected_is_direct_detail() {
            return self
                .direct_detail
                .as_ref()
                .filter(|snapshot| Some(snapshot.request.id) == self.selected);
        }
        if let Some(snapshot) = self.direct_detail.as_ref()
            && Some(snapshot.request.id) == self.selected
        {
            return Some(snapshot);
        }
        self.rows
            .iter()
            .find(|r| Some(r.request.id) == self.selected)
    }
    pub fn direct_detail_id(&self) -> Option<DecisionId> {
        self.direct_detail_id
    }
    fn selected_is_direct_detail(&self) -> bool {
        self.selected.is_some() && self.direct_detail_id == self.selected
    }
    pub fn move_selection(&mut self, delta: isize) -> Option<DecisionId> {
        let visible = self.ordered_visible_ids();
        let current = self
            .selected
            .and_then(|id| visible.iter().position(|candidate| *candidate == id));
        let id = visible[crate::list_nav::step_clamped(current, visible.len(), delta)?];
        self.select(Some(id));
        Some(id)
    }
    pub fn snooze_selected(&mut self) -> Option<DecisionId> {
        if !self.can_answer() {
            return None;
        }
        let id = self.selected?;
        let position = self
            .ordered_visible_ids()
            .iter()
            .position(|candidate| *candidate == id)
            .unwrap_or_default();
        self.snoozed.insert(id);
        let visible = self.ordered_visible_ids();
        let next = visible
            .get(position)
            .or_else(|| {
                position
                    .checked_sub(1)
                    .and_then(|previous| visible.get(previous))
            })
            .copied();
        self.select(next);
        Some(id)
    }
    pub fn undo_snooze(&mut self, id: DecisionId) -> bool {
        self.snoozed.remove(&id)
    }
    pub fn displayed_waiting_count(&self, count: usize) -> usize {
        count.saturating_sub(self.snoozed.len())
    }
    #[cfg(test)]
    pub fn set_project_names(&mut self, names: HashMap<ProjectId, String>) {
        self.project_names = names;
    }
    pub fn apply_load_metadata(
        &mut self,
        request: CommandId,
        project_names: Option<HashMap<ProjectId, String>>,
        authorized_projects: Option<Vec<ProjectId>>,
        seat_names: HashMap<(ProjectId, SeatId), String>,
        inbox_count: Option<InboxCountState>,
        append: bool,
    ) -> bool {
        if request != self.request {
            return false;
        }
        if append {
            self.seat_names.extend(seat_names);
        } else {
            if let Some(names) = project_names {
                self.project_names = names;
            }
            if let Some(projects) = authorized_projects {
                self.authorized_projects = projects;
            }
            self.seat_names = seat_names;
            if let Some(count) = inbox_count {
                self.inbox_count = count;
            }
        }
        true
    }
    pub fn visible_rows(&self) -> impl Iterator<Item = &DecisionSnapshot> {
        self.ordered_visible_ids()
            .into_iter()
            .filter_map(|id| self.rows.iter().find(|row| row.request.id == id))
    }
    fn ordered_visible_ids(&self) -> Vec<DecisionId> {
        let mut groups = self
            .rows
            .iter()
            .filter(|row| !self.snoozed.contains(&row.request.id))
            .fold(
                HashMap::<ProjectId, (String, Vec<DecisionId>)>::new(),
                |mut groups, row| {
                    let project = row.request.scope.project();
                    let name = self
                        .project_names
                        .get(&project)
                        .cloned()
                        .unwrap_or_else(|| project.to_string());
                    groups
                        .entry(project)
                        .or_insert_with(|| (name, Vec::new()))
                        .1
                        .push(row.request.id);
                    groups
                },
            )
            .into_iter()
            .map(|(project, (name, decisions))| (project, name, decisions))
            .collect::<Vec<_>>();
        groups.sort_by(|(left_id, left, _), (right_id, right, _)| {
            left.to_lowercase()
                .cmp(&right.to_lowercase())
                .then_with(|| left_id.cmp(right_id))
        });
        groups
            .into_iter()
            .flat_map(|(_, _, decisions)| decisions)
            .collect()
    }
    pub fn can_answer(&self) -> bool {
        self.status == InboxStatus::Ready
            && self.pending_answer.is_none()
            && self
                .reconciling
                .is_none_or(|(id, _)| self.selected != Some(id))
            && !self
                .selected
                .is_some_and(|id| self.reconciliation_unknown.contains(&id))
            && (self.selected_is_direct_detail()
                || self.filter == DecisionInboxFilter::WaitingOnYou)
            && self.selected().is_some_and(|r| {
                r.request.state == DecisionState::Open
                    && r.request
                        .current_hop
                        .and_then(|n| usize::try_from(n).ok())
                        .and_then(|n| r.request.route.get(n))
                        .is_some_and(|h| h.holder == Actor::User)
            })
    }

    pub fn begin_direct_detail(&mut self, decision: DecisionId) -> bool {
        self.direct_detail_id = Some(decision);
        self.direct_detail = None;
        self.select_internal(Some(decision), true)
    }

    pub fn finish_direct_detail(
        &mut self,
        decision: DecisionId,
        snapshot: Option<DecisionSnapshot>,
    ) -> bool {
        if self.selected != Some(decision) || self.direct_detail_id != Some(decision) {
            return false;
        }
        self.direct_detail = snapshot.filter(|snapshot| snapshot.request.id == decision);
        true
    }

    pub fn begin_direct_detail_refresh(&mut self, decision: DecisionId) -> bool {
        if self.selected != Some(decision) || self.direct_detail_id != Some(decision) {
            return false;
        }
        self.direct_detail = None;
        true
    }

    pub fn begin_reconciliation(&mut self, decision: DecisionId) -> Option<CommandId> {
        if self.selected != Some(decision) || self.selected().is_none() {
            return None;
        }
        let request = CommandId::new();
        self.reconciling = Some((decision, request));
        self.preserve_selected_load = Some((decision, self.request));
        self.reconciliation_unknown.insert(decision);
        self.answer_status = Some(
            "This question changed elsewhere. Checking its current status. Your draft is kept."
                .into(),
        );
        Some(request)
    }

    pub fn needs_reconciliation(&self, decision: DecisionId) -> bool {
        self.reconciliation_unknown.contains(&decision)
            && self
                .reconciling
                .is_none_or(|(pending, _)| pending != decision)
    }

    pub fn finish_reconciliation(
        &mut self,
        decision: DecisionId,
        request: CommandId,
        result: Result<Option<DecisionSnapshot>, String>,
    ) -> bool {
        if self.selected != Some(decision) || self.reconciling != Some((decision, request)) {
            return false;
        }
        self.reconciling = None;
        match result {
            Ok(Some(snapshot)) => {
                self.reconciliation_unknown.remove(&decision);
                if self.direct_detail_id == Some(decision) {
                    self.direct_detail = Some(snapshot);
                } else if let Some(row) =
                    self.rows.iter_mut().find(|row| row.request.id == decision)
                {
                    *row = snapshot;
                } else {
                    self.rows.push(snapshot);
                }
                self.answer_status = Some(
                    "This question changed elsewhere. Review its current status before answering. Your draft is kept."
                        .into(),
                );
            }
            Ok(None) => {
                self.answer_status = Some(
                    "This question is no longer available. Your draft is kept. Refresh to check again."
                        .into(),
                );
            }
            Err(_) => {
                self.answer_status = Some(
                    "Could not confirm this question’s current status. Your draft is kept. Refresh to retry."
                        .into(),
                );
            }
        }
        true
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
        self.pending_answer_receipt = Some(
            self.selected()
                .and_then(|row| {
                    row.request
                        .response_options
                        .iter()
                        .find(|option| option.id == input.answer.selected_option)
                        .and_then(|option| {
                            answer_receipt_option_label(option, &input.answer.payload)
                        })
                })
                .map_or_else(
                    || "Answer recorded".to_owned(),
                    |(action, label)| format!("{action}: {label}"),
                ),
        );
        self.pending_answer = Some(input);
        self.answer_in_flight = true;
        self.answer_retry_in_flight = false;
        self.answer_confirmation = None;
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
        self.answer_retry_in_flight = true;
        self.answer_status = Some("Retrying your answer…".into());
        Some(input)
    }
    /// Complete only a definitive Runtime rejection that guarantees no answer was committed.
    /// Transport failures and unknown outcomes must use `finish_answer` and exact-command retry.
    pub fn finish_rejected_answer(&mut self, command: CommandId, reason: AnswerRejection) -> bool {
        let Some(decision) = self
            .pending_answer
            .as_ref()
            .filter(|input| input.answer.command == command)
            .map(|input| input.answer.decision)
        else {
            return false;
        };
        self.pending_answer = None;
        self.pending_answer_receipt = None;
        self.answer_in_flight = false;
        self.answer_retry_in_flight = false;
        self.status = InboxStatus::Loading;
        self.loading_since = Instant::now();
        self.set_answer_status(decision, format!(
            "Answer rejected: {}. Refresh the question before trying again. Your draft is kept.",
            reason.message()
        ));
        true
    }

    pub fn finish_answer(&mut self, command: CommandId, result: Result<(), String>) -> bool {
        if !self.finish_answer_attempt(command) {
            return false;
        }
        match result {
            Ok(()) => {
                let Some(input) = self.pending_answer.take() else {
                    self.answer_in_flight = false;
                    return false;
                };
                let id = input.answer.decision;
                self.selection_after_removal = self
                    .ordered_visible_ids()
                    .iter()
                    .position(|candidate| *candidate == id);
                let confirmation = self
                    .pending_answer_receipt
                    .take()
                    .unwrap_or_else(|| "Answer recorded".to_owned());
                if self.selected == Some(id) {
                    self.answer_confirmation = Some(confirmation);
                } else {
                    self.answer_confirmation = None;
                }
                self.drafts.remove(&id);
                if self.selected == Some(id) {
                    self.draft.clear();
                }
                self.status = InboxStatus::Loading;
                self.set_answer_status(id, "Answer recorded · not delivered yet".into());
            }
            Err(error) => {
                let Some(decision) = self
                    .pending_answer
                    .as_ref()
                    .filter(|input| input.answer.command == command)
                    .map(|input| input.answer.decision)
                else {
                    return false;
                };
                self.set_answer_status(
                    decision,
                    format!("Couldn't save your answer: {error}. Your draft is kept."),
                );
            }
        }
        true
    }

    pub fn finish_answer_with_status(&mut self, command: CommandId, status: String) -> bool {
        let Some(decision) = self
            .pending_answer
            .as_ref()
            .filter(|pending| pending.answer.command == command)
            .map(|pending| pending.answer.decision)
        else {
            return false;
        };
        if !self.finish_answer_attempt(command) {
            return false;
        }
        self.set_answer_status(decision, status);
        true
    }

    fn set_answer_status(&mut self, decision: DecisionId, status: String) {
        if self.selected == Some(decision) {
            self.answer_status = Some(status);
        } else {
            self.answer_statuses.insert(decision, status);
        }
    }

    fn finish_answer_attempt(&mut self, command: CommandId) -> bool {
        if self
            .pending_answer
            .as_ref()
            .is_none_or(|pending| pending.answer.command != command)
        {
            return false;
        }
        self.answer_in_flight = false;
        self.answer_retry_in_flight = false;
        true
    }
}

fn answer_receipt_option_label(
    option: &DecisionOption,
    payload: &DecisionResponsePayload,
) -> Option<(&'static str, String)> {
    match payload {
        DecisionResponsePayload::Approve if option.response == DecisionResponseKind::Approve => {
            Some(("Approved", option.label.clone()))
        }
        DecisionResponsePayload::Choose { value }
            if option.response == DecisionResponseKind::Choose
                && choose_value_is_listed(option, value) =>
        {
            Some((
                "Answered",
                crate::decisions_view::presentation::option_button_label(&option.label, payload),
            ))
        }
        DecisionResponsePayload::Reject { reason: None }
            if option.response == DecisionResponseKind::Reject =>
        {
            Some(("Answered", option.label.clone()))
        }
        DecisionResponsePayload::Defer { .. } if option.response == DecisionResponseKind::Defer => {
            Some(("Answered", option.label.clone()))
        }
        _ => None,
    }
}

fn choose_value_is_listed(option: &DecisionOption, value: &DecisionValue) -> bool {
    match option.constraints.iter().find_map(|constraint| {
        if let DecisionConstraint::AllowedValues(values) = constraint {
            Some(values)
        } else {
            None
        }
    }) {
        Some(values) => values.contains(value),
        None => matches!(value, DecisionValue::Text(text) if text == &option.label),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hull_core::*;

    #[test]
    fn failed_scope_refresh_hides_old_decision_and_preserves_its_answer_retry() {
        let (snapshot, input) = fixture();
        let decision = snapshot.request.id;
        let mut state = InboxState {
            status: InboxStatus::Ready,
            ..InboxState::default()
        };
        assert!(state.begin_direct_detail(decision));
        assert!(state.finish_direct_detail(decision, Some(snapshot.clone())));
        state.draft = "A's draft".into();
        assert!(state.begin_answer(input.clone()));

        state.clear_for_project_scope_change();
        assert_eq!(state.rows.as_slice(), &[]);
        assert_eq!(state.direct_detail_id(), None);
        assert!(state.selected().is_none());
        assert!(!state.can_answer());
        assert!(!state.can_retry_answer());
        assert_eq!(
            state
                .pending_answer
                .as_ref()
                .map(|pending| pending.answer.command),
            Some(input.answer.command),
            "switching scope must not cancel the submitted answer"
        );

        let project_b_load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(project_b_load, Err("Project B unavailable".into()), false));
        assert_eq!(state.status, InboxStatus::Failed);
        assert_eq!(state.rows.as_slice(), &[]);
        assert!(state.selected().is_none());
        assert!(!state.can_answer());
        assert!(!state.can_retry_answer());

        assert!(state.finish_answer(input.answer.command, Err("unknown outcome".into())));
        assert!(state.answer_status.is_none());
        assert_eq!(
            state
                .pending_answer
                .as_ref()
                .map(|pending| pending.answer.command),
            Some(input.answer.command)
        );

        let project_a_reload = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(project_a_reload, Ok(page(vec![snapshot])), false));
        assert_eq!(state.selected, Some(decision));
        assert!(state.can_retry_answer());
        assert_eq!(state.draft, "A's draft");
        assert!(
            state
                .answer_status
                .as_deref()
                .is_some_and(|status| status.contains("unknown outcome"))
        );
        assert_eq!(
            state
                .pending_answer
                .as_ref()
                .map(|pending| pending.answer.command),
            Some(input.answer.command)
        );
    }

    #[test]
    fn successful_old_scope_answer_does_not_show_confirmation_in_the_new_scope() {
        let (snapshot, input) = fixture();
        let mut state = InboxState {
            rows: vec![snapshot.clone()],
            selected: Some(snapshot.request.id),
            status: InboxStatus::Ready,
            ..InboxState::default()
        };
        assert!(state.begin_answer(input.clone()));
        state.clear_for_project_scope_change();

        assert!(state.finish_answer(input.answer.command, Ok(())));
        assert!(state.answer_confirmation.is_none());
        assert!(state.answer_status.is_none());
        assert!(state.pending_answer.is_none());

        let project_a_reload = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(project_a_reload, Ok(page(vec![snapshot])), false));
        assert_eq!(state.selected, Some(input.answer.decision));
        assert_eq!(
            state.answer_status.as_deref(),
            Some("Answer recorded · not delivered yet"),
            "suppressing the cross-scope toast must not discard A's answer outcome"
        );
    }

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
    fn direct_detail_stays_separate_from_inbox_rows_and_pagination() {
        let (listed, _) = fixture();
        let (direct, _) = fixture();
        let listed_id = listed.request.id;
        let direct_id = direct.request.id;
        let direct_question = direct.request.question.clone();
        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        let mut loaded_page = page(vec![listed]);
        loaded_page.next = Some(DecisionInboxCursor {
            actor: Actor::User,
            authorized_projects: Vec::new(),
            filter: DecisionInboxFilter::WaitingOnYou,
            high_water: EventCursor::new(7),
            after: None,
        });
        state.finish_load(load, Ok(loaded_page), false);
        let cursor = state.next.clone();

        assert!(state.begin_direct_detail(direct_id));
        assert!(state.finish_direct_detail(direct_id, Some(direct)));
        assert_eq!(state.direct_detail_id(), Some(direct_id));
        assert_eq!(state.selected().unwrap().request.question, direct_question);
        assert_eq!(state.rows.len(), 1);
        assert_eq!(state.next, cursor);

        assert!(state.select(Some(listed_id)));
        assert_eq!(state.direct_detail_id(), None);
        assert_eq!(state.rows.len(), 1);
        assert_eq!(state.next, cursor);
    }

    #[test]
    fn inbox_reload_cannot_reactivate_stale_direct_detail_after_answer() {
        let (snapshot, input) = fixture();
        let decision = snapshot.request.id;
        let mut state = InboxState::default();
        let initial_load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(initial_load, Ok(page(vec![])), false));
        assert!(state.begin_direct_detail(decision));
        assert!(state.finish_direct_detail(decision, Some(snapshot.clone())));
        assert!(state.can_answer());

        assert!(state.begin_answer(input.clone()));
        assert!(state.finish_answer(input.answer.command, Ok(())));
        assert!(state.pending_answer.is_none());

        // Hold the direct-detail refresh while the concurrent Inbox refresh completes first.
        assert!(state.begin_direct_detail_refresh(decision));
        let inbox_refresh = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(inbox_refresh, Ok(page(vec![snapshot.clone()])), false,));
        assert_eq!(state.status, InboxStatus::Ready);
        assert!(state.selected().is_none());
        assert!(!state.can_answer());
        assert!(!state.begin_answer(input));

        let mut answered = snapshot;
        answered.request.state = DecisionState::Answered;
        assert!(state.finish_direct_detail(decision, Some(answered)));
        assert_eq!(
            state.selected().map(|detail| detail.request.state),
            Some(DecisionState::Answered)
        );
        assert!(!state.can_answer());
    }

    #[test]
    fn direct_waiting_decision_stays_read_only_while_reconciliation_is_unknown() {
        let (snapshot, _) = fixture();
        let decision = snapshot.request.id;
        let mut state = InboxState {
            status: InboxStatus::Ready,
            filter: DecisionInboxFilter::Answered,
            ..InboxState::default()
        };

        assert!(state.begin_direct_detail(decision));
        assert!(state.finish_direct_detail(decision, Some(snapshot)));
        assert!(state.can_answer());

        let reconciliation = state
            .begin_reconciliation(decision)
            .expect("selected direct decision can reconcile");
        assert!(!state.can_answer());
        assert!(state.finish_reconciliation(
            decision,
            reconciliation,
            Err("runtime unavailable".into())
        ));
        assert!(!state.can_answer());
    }

    #[test]
    fn navigation_follows_project_groups_and_snooze_can_be_undone() {
        let (alpha, _) = fixture();
        let (beta, _) = fixture();
        let alpha_project = alpha.request.scope.project();
        let beta_project = beta.request.scope.project();
        let alpha_id = alpha.request.id;
        let beta_id = beta.request.id;
        let mut state = InboxState::default();
        state.set_project_names(HashMap::from([
            (alpha_project, "Alpha".to_owned()),
            (beta_project, "Beta".to_owned()),
        ]));
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        state.finish_load(load, Ok(page(vec![beta, alpha])), false);

        assert_eq!(state.selected, Some(alpha_id));
        assert_eq!(state.move_selection(1), Some(beta_id));
        assert_eq!(state.snooze_selected(), Some(beta_id));
        assert_eq!(
            state
                .visible_rows()
                .map(|row| row.request.id)
                .collect::<Vec<_>>(),
            vec![alpha_id]
        );
        assert_eq!(state.displayed_waiting_count(2), 1);
        assert!(state.undo_snooze(beta_id));
        assert_eq!(state.displayed_waiting_count(2), 2);
        assert_eq!(state.visible_rows().count(), 2);
        assert_eq!(state.move_selection(-1), Some(alpha_id));
    }

    #[test]
    fn accepted_row_selects_the_item_that_takes_its_place_after_refresh() {
        let (first, _) = fixture();
        let (selected, input) = fixture();
        let (third, _) = fixture();
        let first_id = first.request.id;
        let selected_id = selected.request.id;
        let third_id = third.request.id;
        let project = first.request.scope.project();
        let mut selected = selected;
        let mut third = third;
        selected.request.scope = first.request.scope;
        third.request.scope = first.request.scope;
        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        state.finish_load(
            load,
            Ok(page(vec![first.clone(), selected.clone(), third.clone()])),
            false,
        );

        assert_eq!(state.move_selection(1), Some(selected_id));
        assert!(state.begin_answer(input.clone()));
        assert!(state.finish_answer(input.answer.command, Ok(())));
        let refresh = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(refresh, Ok(page(vec![first, third])), false));

        assert_eq!(state.selected, Some(third_id));
        assert_ne!(state.selected, Some(first_id));
        assert_eq!(project, state.selected().unwrap().request.scope.project());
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

    #[test]
    fn retry_stays_marked_in_flight_and_blocks_new_answers_until_result() {
        let (snapshot, input) = fixture();
        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        state.finish_load(load, Ok(page(vec![snapshot])), false);

        assert!(state.begin_answer(input.clone()));
        assert!(state.finish_answer(input.answer.command, Err("unknown outcome".into())));
        assert!(state.can_retry_answer());
        assert!(!state.answer_retry_in_flight);

        let retry = state.retry_answer().expect("failed answer can be retried");
        assert_eq!(retry.answer.command, input.answer.command);
        assert!(state.answer_retry_in_flight);
        assert_eq!(
            state.answer_status.as_deref(),
            Some("Retrying your answer…")
        );
        assert!(!state.can_answer());
        assert!(!state.begin_answer(input.clone()));
        assert_eq!(
            state
                .pending_answer
                .as_ref()
                .map(|pending| pending.answer.command),
            Some(input.answer.command),
            "an in-flight retry keeps the original answer command"
        );

        assert!(state.finish_answer(retry.answer.command, Err("still unavailable".into())));
        assert!(!state.answer_retry_in_flight);
        assert!(state.can_retry_answer());
    }

    #[test]
    fn explicit_retry_status_keeps_the_same_answer_command_retryable() {
        let (snapshot, input) = fixture();
        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        state.finish_load(load, Ok(page(vec![snapshot])), false);
        assert!(state.begin_answer(input.clone()));

        let status = "Couldn't confirm the result. Your draft is kept. Repeating this attempt won't answer twice.";
        assert!(state.finish_answer_with_status(input.answer.command, status.to_owned()));

        assert_eq!(state.answer_status.as_deref(), Some(status));
        assert!(state.can_retry_answer());
        let retry = state.retry_answer().expect("same answer remains retryable");
        assert_eq!(retry.answer.command, input.answer.command);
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
                review_links: Vec::new(),
            },
            blocker_pin: None,
            source_run: None,
            model_proposal: None,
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
                    value: DecisionValue::Text("Keep".into()),
                },
                proposal: None,
                model_proposal: None,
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
    fn stale_load_cannot_replace_inbox_metadata_or_count() {
        let mut state = InboxState::default();
        let old_request = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        let existing_project = ProjectId::new();
        state
            .project_names
            .insert(existing_project, "Current project".into());
        state.inbox_count = InboxCountState::Ready(7);
        let current_request = state.begin_load(DecisionInboxFilter::WaitingOnYou);

        assert!(!state.apply_load_metadata(
            old_request,
            Some(HashMap::from([(ProjectId::new(), "Stale project".into())])),
            Some(vec![ProjectId::new()]),
            HashMap::new(),
            Some(InboxCountState::Ready(0)),
            false,
        ));
        assert_eq!(state.inbox_count, InboxCountState::Ready(7));
        assert_eq!(
            state
                .project_names
                .get(&existing_project)
                .map(String::as_str),
            Some("Current project")
        );
        assert_eq!(state.authorized_projects, vec![]);

        assert!(state.apply_load_metadata(
            current_request,
            Some(HashMap::new()),
            Some(vec![]),
            HashMap::new(),
            Some(InboxCountState::Ready(2)),
            false,
        ));
        assert_eq!(state.inbox_count, InboxCountState::Ready(2));
    }

    #[test]
    fn external_refresh_keeps_selected_draft_and_blocks_unknown_answer() {
        let (snapshot, _) = fixture();
        let id = snapshot.request.id;
        let mut state = InboxState::default();
        let initial = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(initial, Ok(page(vec![snapshot])), false));
        assert!(state.select(Some(id)));
        state.draft = "Keep the existing choice".into();

        let reconciliation = state.begin_reconciliation(id).unwrap();
        let refresh = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(refresh, Ok(page(vec![])), false));
        assert_eq!(state.selected, Some(id));
        assert_eq!(state.draft, "Keep the existing choice");
        assert!(!state.can_answer());

        assert!(state.finish_reconciliation(id, reconciliation, Err("offline".into())));
        assert!(state.selected().is_some());
        assert_eq!(state.draft, "Keep the existing choice");
        assert!(!state.can_answer());
        assert!(
            state
                .answer_status
                .as_deref()
                .is_some_and(|message| message.contains("Could not confirm"))
        );
    }

    #[test]
    fn stale_external_lookup_cannot_replace_the_current_reconciliation() {
        let (snapshot, _) = fixture();
        let id = snapshot.request.id;
        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(load, Ok(page(vec![snapshot.clone()])), false));
        assert!(state.select(Some(id)));

        let stale_request = state.begin_reconciliation(id).unwrap();
        let current_request = state.begin_reconciliation(id).unwrap();
        assert!(!state.finish_reconciliation(id, stale_request, Ok(Some(snapshot.clone()))));
        assert!(!state.can_answer());
        assert!(state.finish_reconciliation(id, current_request, Ok(Some(snapshot))));
        assert!(state.can_answer());
    }

    #[test]
    fn stale_inbox_page_cannot_overwrite_authoritative_selected_decision() {
        let (snapshot, _) = fixture();
        let id = snapshot.request.id;
        let mut state = InboxState::default();
        let initial = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(initial, Ok(page(vec![snapshot.clone()])), false));
        assert!(state.select(Some(id)));
        state.draft = "Keep this draft".into();

        let stale_page_request = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        let reconciliation = state.begin_reconciliation(id).unwrap();
        let mut authoritative = snapshot.clone();
        authoritative.request.state = DecisionState::Answered;
        assert!(state.finish_reconciliation(id, reconciliation, Ok(Some(authoritative)),));

        assert!(state.finish_load(stale_page_request, Ok(page(vec![snapshot])), false,));
        assert_eq!(state.selected, Some(id));
        assert_eq!(state.draft, "Keep this draft");
        assert_eq!(
            state.selected().map(|row| row.request.state),
            Some(DecisionState::Answered)
        );
        assert!(!state.can_answer());
    }

    #[test]
    fn failure_keeps_exact_retry_success_waits_for_refresh() {
        let (snapshot, input) = fixture();
        let mut s = InboxState::default();
        let request = s.begin_load(DecisionInboxFilter::WaitingOnYou);
        s.finish_load(request, Ok(page(vec![snapshot])), false);
        s.draft = "Keep my draft".into();
        s.answer_confirmation = Some("Answered: Previous answer".into());
        assert!(s.begin_answer(input.clone()));
        assert_eq!(s.answer_confirmation, None);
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
        assert_eq!(s.answer_confirmation.as_deref(), Some("Answered: Keep"));
        let refresh = s.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert_eq!(s.answer_confirmation.as_deref(), Some("Answered: Keep"));
        assert!(s.finish_load(refresh, Ok(page(vec![])), false));
        assert_eq!(s.answer_confirmation.as_deref(), Some("Answered: Keep"));
        assert!(s.select(None));
        assert_eq!(s.answer_confirmation, None);
        s.answer_confirmation = Some("Answered: Keep".into());
        s.change_filter(DecisionInboxFilter::Answered);
        assert_eq!(s.answer_confirmation, None);
        s.status = InboxStatus::Disconnected;
        assert!(!s.can_answer());
    }

    #[test]
    fn answer_confirmation_names_the_selected_option() {
        let (mut snapshot, mut input) = fixture();
        let selected_option = DecisionOptionId::new();
        snapshot.request.response_options.push(DecisionOption {
            id: selected_option,
            response: DecisionResponseKind::Choose,
            label: "Wait for more evidence".into(),
            constraints: vec![],
            action: None,
        });
        input.answer.payload = DecisionResponsePayload::Choose {
            value: DecisionValue::Text("Wait for more evidence".into()),
        };
        input.answer.selected_option = selected_option;

        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(load, Ok(page(vec![snapshot])), false));
        assert!(state.begin_answer(input.clone()));
        assert!(state.finish_answer(input.answer.command, Ok(())));

        assert_eq!(
            state.answer_confirmation.as_deref(),
            Some("Answered: Wait for more evidence")
        );
    }

    #[test]
    fn answer_receipt_names_the_selected_allowed_value_button() {
        let (mut snapshot, mut input) = fixture();
        let option = &mut snapshot.request.response_options[0];
        option.label = "Capacity".into();
        option.constraints = vec![DecisionConstraint::AllowedValues(vec![
            DecisionValue::Count(4),
            DecisionValue::Count(2),
        ])];
        input.answer.payload = DecisionResponsePayload::Choose {
            value: DecisionValue::Count(2),
        };

        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(load, Ok(page(vec![snapshot])), false));
        assert!(state.begin_answer(input.clone()));
        assert!(state.finish_answer(input.answer.command, Ok(())));

        assert_eq!(
            state.answer_confirmation.as_deref(),
            Some("Answered: Capacity 2")
        );
    }

    #[test]
    fn approval_receipt_survives_row_removal_during_completion() {
        let (mut snapshot, mut input) = fixture();
        snapshot.request.question_kind = DecisionQuestionKind::ApproveAction;
        snapshot.request.response_options[0].response = DecisionResponseKind::Approve;
        snapshot.request.response_options[0].label = "Apply this edit".into();
        let path = ProjectRelativePath::new("src/worker.rs").expect("project-relative action path");
        let hash = ContentHash::sha256(b"approval receipt fixture");
        snapshot.request.response_options[0].action = Some(PinnedAction {
            artifact: ArtifactRef {
                path: path.clone(),
                content_hash: hash.clone(),
                media_type: Some("text/plain".into()),
            },
            source_revision: SourceRevision::new(path, hash),
        });
        input.answer.payload = hull_core::DecisionResponsePayload::Approve;

        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(load, Ok(page(vec![snapshot])), false));
        assert!(state.begin_answer(input.clone()));
        state.rows.clear();
        assert!(state.finish_answer(input.answer.command, Ok(())));

        assert_eq!(
            state.answer_confirmation.as_deref(),
            Some("Approved: Apply this edit")
        );
        assert_eq!(
            state.answer_status.as_deref(),
            Some("Answer recorded · not delivered yet")
        );
    }

    #[test]
    fn typed_resolve_block_answer_with_option_present_uses_a_neutral_receipt() {
        let (mut snapshot, mut input) = fixture();
        let decision = snapshot.request.id;
        snapshot.request.question_kind = DecisionQuestionKind::ResolveBlock;
        snapshot.request.blocked.count = 1;
        snapshot.request.response_options[0].response = DecisionResponseKind::ResolveBlock;
        snapshot.request.response_options[0].label = "Provide an answer".into();
        input.answer.payload = hull_core::DecisionResponsePayload::ResolveBlock {
            answer: "The task is unblocked".into(),
        };
        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(load, Ok(page(vec![snapshot])), false));
        assert!(state.begin_answer(input.clone()));
        assert!(state.finish_answer(input.answer.command, Ok(())));

        assert_eq!(
            state.answer_confirmation.as_deref(),
            Some("Answer recorded")
        );
        assert_eq!(state.rows[0].request.id, decision);
    }

    #[test]
    fn typed_choose_answer_with_option_present_uses_a_neutral_receipt() {
        let (snapshot, mut input) = fixture();
        input.answer.payload = DecisionResponsePayload::Choose {
            value: DecisionValue::Text("A custom direction".into()),
        };
        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(load, Ok(page(vec![snapshot])), false));
        assert!(state.begin_answer(input.clone()));
        assert!(state.finish_answer(input.answer.command, Ok(())));

        assert_eq!(
            state.answer_confirmation.as_deref(),
            Some("Answer recorded")
        );
    }

    #[test]
    fn choice_receipt_survives_row_removal_during_completion() {
        let (snapshot, input) = fixture();
        let mut state = InboxState::default();
        let load = state.begin_load(DecisionInboxFilter::WaitingOnYou);
        assert!(state.finish_load(load, Ok(page(vec![snapshot])), false));
        assert!(state.begin_answer(input.clone()));
        state.rows.clear();
        assert!(state.finish_answer(input.answer.command, Ok(())));

        assert_eq!(state.answer_confirmation.as_deref(), Some("Answered: Keep"));
        assert_eq!(
            state.answer_status.as_deref(),
            Some("Answer recorded · not delivered yet")
        );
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
