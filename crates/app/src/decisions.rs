//! Inbox presentation state. Runtime remains the authority for every durable fact.
use hull_core::{
    Actor, CommandId, DecisionConstraint, DecisionId, DecisionOption, DecisionResponseKind,
    DecisionResponsePayload, DecisionSnapshot, DecisionState, DecisionValue, ProjectId, SeatId,
};
use hull_runtime::{AnswerDecisionInput, AnswerRejection, DecisionInboxFilter, DecisionInboxPage};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InboxStatus {
    Loading,
    Ready,
    Failed,
    Disconnected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InboxTab {
    NeedsYou,
    Answered,
}

impl InboxTab {
    pub const fn from_filter(filter: DecisionInboxFilter) -> Self {
        match filter {
            DecisionInboxFilter::WaitingOnYou | DecisionInboxFilter::InProgressElsewhere => {
                Self::NeedsYou
            }
            DecisionInboxFilter::Answered => Self::Answered,
        }
    }

    pub const fn runtime_filter(self) -> DecisionInboxFilter {
        match self {
            Self::NeedsYou => DecisionInboxFilter::WaitingOnYou,
            Self::Answered => DecisionInboxFilter::Answered,
        }
    }
}

/// Count state shared with the sidebar. Unknown data is never rendered as zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InboxCountState {
    Loading,
    Ready(usize),
    Failed,
}

#[derive(Default)]
pub(crate) struct HandlingLoadState {
    pub error: bool,
    pub loading: bool,
}

pub(crate) struct InboxState {
    pub filter: InboxTab,
    pub rows: Vec<DecisionSnapshot>,
    pub handling_rows: Vec<DecisionSnapshot>,
    pub handling_count: Option<usize>,
    pub handling_next: Option<DecisionId>,
    pub handling_expanded: bool,
    pub handling_load: HandlingLoadState,
    pub selected: Option<DecisionId>,
    direct_detail_id: Option<DecisionId>,
    direct_detail: Option<DecisionSnapshot>,
    pub next: Option<DecisionId>,
    pub status: InboxStatus,
    pub error: Option<String>,
    pub draft: String,
    pub pending_answer: Option<AnswerDecisionInput>,
    pending_answer_receipt: Option<String>,
    pub answer_status: Option<String>,
    pub answer_confirmation: Option<String>,
    pub answer_in_flight: bool,
    pub inbox_count: InboxCountState,
    pub project_names: HashMap<ProjectId, String>,
    pub seat_names: HashMap<(ProjectId, SeatId), String>,
    pub authorized_projects: Vec<ProjectId>,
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
            filter: InboxTab::NeedsYou,
            rows: vec![],
            handling_rows: vec![],
            handling_count: None,
            handling_next: None,
            handling_expanded: false,
            handling_load: HandlingLoadState::default(),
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
            inbox_count: InboxCountState::Loading,
            project_names: HashMap::new(),
            seat_names: HashMap::new(),
            authorized_projects: Vec::new(),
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
    pub fn change_filter(&mut self, filter: InboxTab) {
        if self.filter != filter {
            self.select(None);
        }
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
        self.handling_rows.clear();
        self.handling_count = None;
        self.handling_next = None;
        self.handling_expanded = false;
        self.handling_load = HandlingLoadState::default();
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

    pub fn begin_load(&mut self, filter: InboxTab) -> CommandId {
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
                self.direct_detail_id != Some(id)
                    && !self
                        .rows
                        .iter()
                        .chain(&self.handling_rows)
                        .any(|r| r.request.id == id)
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
        // Leaving a failed answer abandons its retry, never resending it automatically.
        if self.pending_answer.is_some() {
            self.pending_answer = None;
            self.pending_answer_receipt = None;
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
                if !self.answer_in_flight
                    && self.selected_has_pending_answer()
                    && self
                        .selected()
                        .is_some_and(|snapshot| snapshot.request.state != DecisionState::Open)
                {
                    self.pending_answer = None;
                    self.pending_answer_receipt = None;
                }
                if !self
                    .rows
                    .iter()
                    .chain(&self.handling_rows)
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
                        self.select_internal(next, next.is_some());
                    }
                }
                self.next = page.next_after_id;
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
            .chain(&self.handling_rows)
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
        self.ordered_visible_ids().into_iter().filter_map(|id| {
            self.rows
                .iter()
                .chain(&self.handling_rows)
                .find(|row| row.request.id == id)
        })
    }
    pub(crate) fn grouped_visible_ids(&self) -> Vec<(String, Vec<DecisionId>)> {
        let mut groups = self
            .rows
            .iter()
            .fold(
                HashMap::<Option<ProjectId>, (String, Vec<DecisionId>)>::new(),
                |mut groups, row| {
                    let project = row.request.scope.project();
                    let name = project.map_or_else(
                        || "Hull".to_owned(),
                        |project| {
                            self.project_names
                                .get(&project)
                                .cloned()
                                .unwrap_or_else(|| project.to_string())
                        },
                    );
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
            .map(|(_, name, decisions)| (name, decisions))
            .collect()
    }

    fn ordered_visible_ids(&self) -> Vec<DecisionId> {
        let mut visible: Vec<_> = self
            .grouped_visible_ids()
            .into_iter()
            .flat_map(|(_, decisions)| decisions)
            .collect();
        if self.handling_expanded && self.filter == InboxTab::NeedsYou {
            visible.extend(self.handling_rows.iter().map(|row| row.request.id));
        }
        visible
    }
    pub fn selected_has_pending_answer(&self) -> bool {
        self.pending_answer
            .as_ref()
            .is_some_and(|input| self.selected == Some(input.answer.decision))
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
            && self.selected().is_some_and(|r| {
                let host = r.request.scope.project().is_none();
                r.request.state == DecisionState::Open
                    && (host
                        || !self
                            .handling_rows
                            .iter()
                            .any(|row| row.request.id == r.request.id))
                    && (self.selected_is_direct_detail() || self.filter == InboxTab::NeedsYou)
                    && r.request
                        .current_holder()
                        .is_some_and(|holder| host || holder == Actor::User)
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
        if !self.answer_in_flight
            && self.selected_has_pending_answer()
            && self
                .direct_detail
                .as_ref()
                .is_some_and(|snapshot| snapshot.request.state != DecisionState::Open)
        {
            self.pending_answer = None;
            self.pending_answer_receipt = None;
        }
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
                let request_unchanged = self.selected().is_some_and(|selected| {
                    selected.request == snapshot.request
                        && selected.blocker_pin == snapshot.blocker_pin
                        && selected.source == snapshot.source
                });
                if !request_unchanged
                    && self.direct_detail_id != Some(decision)
                    && self.filter != InboxTab::Answered
                    && snapshot.request.state != DecisionState::Open
                {
                    self.rows.retain(|row| row.request.id != decision);
                    self.handling_rows.retain(|row| row.request.id != decision);
                    self.preserve_selected_load = None;
                    let next = self.ordered_visible_ids().first().copied();
                    self.select_internal(next, true);
                    return true;
                }
                if self.direct_detail_id == Some(decision) {
                    self.direct_detail = Some(snapshot);
                } else if let Some(row) = self
                    .rows
                    .iter_mut()
                    .chain(&mut self.handling_rows)
                    .find(|row| row.request.id == decision)
                {
                    *row = snapshot;
                } else {
                    self.rows.push(snapshot);
                }
                self.answer_status = (!request_unchanged).then(||
                    "This question changed elsewhere. Review its current status before answering. Your draft is kept.".into()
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
            InboxTab::NeedsYou => "Nothing waiting on you",
            InboxTab::Answered => "No answered decisions yet",
        }
    }
    pub fn begin_answer(&mut self, input: AnswerDecisionInput) -> bool {
        if !self.can_answer() || self.selected != Some(input.answer.decision) {
            return false;
        }
        let Some(snapshot) = self.selected() else {
            return false;
        };
        if input.answer.actor != Actor::User
            || input.answer.origin != hull_core::AnswerOrigin::Manual
            || snapshot.request.current_holder().is_none_or(|holder| {
                input
                    .answer
                    .validate_for(&snapshot.request, holder)
                    .is_err()
            })
        {
            self.answer_status =
                Some("This answer no longer matches the question. Your draft is kept.".into());
            return false;
        }
        let receipt = snapshot
            .request
            .response_options
            .iter()
            .find(|option| option.id == input.answer.selected_option)
            .and_then(|option| answer_receipt_option_label(option, &input.answer.payload))
            .map_or_else(
                || "Answer recorded".to_owned(),
                |(action, label)| format!("{action}: {label}"),
            );
        self.pending_answer_receipt = Some(receipt);
        self.pending_answer = Some(input);
        self.answer_in_flight = true;
        self.answer_confirmation = None;
        self.answer_status = Some("Sending answer…".into());
        true
    }
    pub fn can_retry_answer(&self) -> bool {
        !self.answer_in_flight
            && self.selected_has_pending_answer()
            && self
                .reconciling
                .is_none_or(|(decision, _)| self.selected != Some(decision))
            && !self
                .selected
                .is_some_and(|decision| self.reconciliation_unknown.contains(&decision))
            && self
                .selected()
                .is_some_and(|snapshot| snapshot.request.state == DecisionState::Open)
    }
    pub fn retry_answer(&mut self) -> Option<AnswerDecisionInput> {
        if !self.can_retry_answer() {
            return None;
        }
        let input = self.pending_answer.clone()?;
        self.answer_in_flight = true;
        self.answer_status = Some("Sending answer…".into());
        Some(input)
    }

    pub fn finish_retry_check_failed(
        &mut self,
        decision: DecisionId,
        request: CommandId,
        command: CommandId,
        status: String,
    ) -> bool {
        if self.reconciling != Some((decision, request)) {
            return false;
        }
        self.reconciling = None;
        self.reconciliation_unknown.remove(&decision);
        self.preserve_selected_load = None;
        self.finish_answer_with_status(command, status)
    }

    pub fn cancel_pending_answer(&mut self, command: CommandId, status: String) -> bool {
        let Some(decision) = self.finish_answer_attempt(command) else {
            return false;
        };
        self.pending_answer = None;
        self.pending_answer_receipt = None;
        self.set_answer_status(decision, status);
        true
    }
    /// Complete only a definitive Runtime rejection that guarantees no answer was committed.
    /// Transport failures and unknown outcomes must use `finish_answer` and exact-command retry.
    pub fn finish_rejected_answer(&mut self, command: CommandId, reason: AnswerRejection) -> bool {
        let Some(decision) = self.finish_answer_attempt(command) else {
            return false;
        };
        self.pending_answer = None;
        self.pending_answer_receipt = None;
        self.status = InboxStatus::Loading;
        self.loading_since = Instant::now();
        let reason_message = match reason {
            AnswerRejection::QuestionChanged => "The question changed",
            AnswerRejection::QuestionUnavailable => "The question is no longer available",
            AnswerRejection::NotAuthorized => "You are no longer the current answerer",
            AnswerRejection::BlockerChanged => "The blocked work changed",
            AnswerRejection::InvalidAnswer => "The answer does not match the question",
        };
        self.set_answer_status(decision, format!(
            "Answer rejected: {reason_message}. Refresh the question before trying again. Your draft is kept."
        ));
        true
    }

    pub fn finish_answer(&mut self, command: CommandId) -> bool {
        let Some(decision) = self.finish_answer_attempt(command) else {
            return false;
        };
        self.pending_answer = None;
        self.selection_after_removal = self
            .ordered_visible_ids()
            .iter()
            .position(|candidate| *candidate == decision);
        let confirmation = self
            .pending_answer_receipt
            .take()
            .unwrap_or_else(|| "Answer recorded".to_owned());
        if self.selected == Some(decision) {
            self.answer_confirmation = Some(confirmation);
        } else {
            self.answer_confirmation = None;
        }
        self.drafts.remove(&decision);
        if self.selected == Some(decision) {
            self.draft.clear();
        }
        self.status = InboxStatus::Loading;
        self.clear_answer_status(decision);
        true
    }

    pub fn finish_answer_with_status(&mut self, command: CommandId, status: String) -> bool {
        let Some(decision) = self.finish_answer_attempt(command) else {
            return false;
        };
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

    fn finish_answer_attempt(&mut self, command: CommandId) -> Option<DecisionId> {
        let decision = self
            .pending_answer
            .as_ref()
            .filter(|pending| pending.answer.command == command)
            .map(|pending| pending.answer.decision)?;
        self.answer_in_flight = false;
        Some(decision)
    }

    fn clear_answer_status(&mut self, decision: DecisionId) {
        if self.selected == Some(decision) {
            self.answer_status = None;
        } else {
            self.answer_statuses.remove(&decision);
        }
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
pub(crate) mod test_support;
