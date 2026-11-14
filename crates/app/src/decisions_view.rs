//! Native inbox. Presentation is disposable, every answer goes through Runtime.
mod answer;
#[cfg(test)]
use answer::manual_answer_payload;
use answer::{
    ConfirmationKeyAction, confirmation_key_action, default_accept_payload, footer_can_answer,
    option_payloads,
};
mod detail;
mod key_dispatch;
mod keyboard;
mod loading;
pub(crate) mod presentation;
use crate::dictation::Dictation;
use keyboard::{
    InboxActionAvailability, InboxChoiceKey, InboxFocusStop, InboxKeyAction, InboxKeyInputState,
    InboxKeyRoute, InboxKeyRoutingContext, inbox_choice_key, inbox_key_route,
    named_inbox_key_action,
};
#[cfg(test)]
use keyboard::{InboxKeyContext, inbox_key_action, voice_capture_blocks_key};

#[cfg(test)]
pub(crate) mod tests;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

use gpui::{
    Context, Entity, FocusHandle, Focusable, Render, Subscription, Task, Window, actions, div,
    prelude::*, px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, Textarea, TextareaState},
};
use hull_core::{
    Actor, AnswerOrigin, CommandId, DecisionAnswer, DecisionConstraint, DecisionId,
    DecisionOptionId, DecisionResponseKind, DecisionResponsePayload, DecisionValue, ProjectId,
    SeatId, WakeId,
};
use hull_runtime::{AnswerDecisionInput, DecisionInboxFilter};

use crate::{
    decisions::{InboxState, InboxStatus},
    hull_row::HullRow,
    notices::Notices,
    runtime_data::{
        AnswerSubmissionError, ProjectLoadError, ProjectSelection, RuntimeHostData,
        RuntimeProjectData,
    },
    theme::{
        BODY_SIZE, INBOX_ANSWER_INPUT_HEIGHT, INBOX_DECISION_ROW_HEIGHT, INBOX_DETAIL_BREAKPOINT,
        INBOX_LIST_MIN_WIDTH, INBOX_LIST_WIDTH, INBOX_SKELETON_LINE_HEIGHT,
        INBOX_SKELETON_ROW_HEIGHT, LIST_ROW_HEIGHT, META_SIZE, PAGE_TITLE_LINE, TITLE_SIZE,
        spacing,
    },
};

actions!(hull_inbox, [ShowInbox]);
const INBOX_FILTER_ORDER: [&str; 2] = ["Waiting on you", "Answered"];

fn inbox_button_tooltip(mut button: Button, label: String) -> Button {
    gpui::InteractiveElement::interactivity(&mut button).tooltip(move |window, cx| {
        gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
    });
    button
}

pub(crate) struct InboxCountInvalidated;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ConfirmationFocusState {
    #[default]
    Idle,
    InitialCancelPending,
    Active,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfirmationButtonFocus {
    None,
    Cancel,
    Approve,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent focus and detail-visibility facts drive separate inbox interactions."
)]
pub(crate) struct DecisionsView {
    inline: bool,
    inline_source: Option<(
        SeatId,
        hull_core::RunId,
        hull_core::MessageId,
        hull_core::ToolCallId,
    )>,
    inline_refresh_pending: bool,
    interrupted_decisions: HashSet<DecisionId>,
    submitted_decisions: HashMap<DecisionId, Option<ProjectId>>,
    pending_continuation_reads: HashMap<DecisionId, Option<ProjectId>>,
    continuation_read_task: Option<Task<()>>,
    focus_handle: FocusHandle,
    detail_focus_handle: FocusHandle,
    row_focus_handle: FocusHandle,
    list_scroll: gpui::ScrollHandle,
    reveal_selected_row: Rc<Cell<bool>>,
    choice_focus_handle: FocusHandle,
    voice_focus_handle: FocusHandle,
    voice_stop_focus_handle: FocusHandle,
    confirmation_group_focus: FocusHandle,
    confirmation_cancel_focus: FocusHandle,
    confirmation_confirm_focus: FocusHandle,
    confirmation_focus: ConfirmationFocusState,
    choice_selection: Option<(DecisionId, usize)>,
    choice_focus: Option<(DecisionId, usize)>,
    focus_first_row_pending: bool,
    state: InboxState,
    data: RuntimeHostData,
    project_scope: Option<ProjectId>,
    scope_reload_after_answer_pending: bool,
    editor: Entity<TextareaState>,
    editor_decision: Option<DecisionId>,
    dictation: Entity<Dictation>,
    _editor_key_interceptor: Subscription,
    history: Vec<String>,
    history_for: Option<DecisionId>,
    history_task: Option<Task<()>>,
    notices: Notices,
    review_link_activation_pending: Option<(DecisionId, hull_core::ReviewLink)>,
    review_link_activation_request_id: u64,
    pending_review_url_confirmation: Option<PendingReviewUrlConfirmation>,
    review_link_notice: Option<ReviewLinkNotice>,
    confirmation: Option<AnswerDecisionInput>,
    detail_open: bool,
    detail_visible: bool,
    direct_decision_target: Option<(Option<ProjectId>, DecisionId)>,
    direct_decision_projects: Vec<ProjectId>,
    direct_decision_request_id: u64,
    direct_decision_loading: Option<DecisionId>,
    _editor_subscription: Subscription,
    _window_bounds: Option<Subscription>,
    window_handle: gpui::AnyWindowHandle,
    load_task: Option<Task<()>>,
    handling_task: Option<Task<()>>,
    answer_task: Option<Task<()>>,
    _clock: Option<Task<()>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PendingReviewUrlConfirmation {
    project: Option<ProjectId>,
    decision: DecisionId,
    link: hull_core::ReviewLink,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReviewLinkNoticeKind {
    FileNotFound,
    OutsideProject,
    CouldNotOpen,
    Retry,
}

impl ReviewLinkNoticeKind {
    const fn message(self) -> &'static str {
        match self {
            Self::FileNotFound => "File not found.",
            Self::OutsideProject => "Outside this project.",
            Self::CouldNotOpen => "Could not open this link.",
            Self::Retry => "Could not verify this link. Try again.",
        }
    }

    const fn can_retry(self) -> bool {
        matches!(self, Self::Retry)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ReviewLinkNotice {
    decision: DecisionId,
    link: hull_core::ReviewLink,
    kind: ReviewLinkNoticeKind,
}

impl gpui::EventEmitter<InboxCountInvalidated> for DecisionsView {}

impl DecisionsView {
    pub(crate) fn shell_should_defer_escape(&self) -> bool {
        self.detail_open || self.confirmation.is_some()
    }

    pub(crate) fn set_project_scope(
        &mut self,
        project_scope: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let filter_changed =
            project_scope.is_some() && self.state.filter != DecisionInboxFilter::WaitingOnYou;
        if project_scope.is_some() {
            self.state.change_filter(DecisionInboxFilter::WaitingOnYou);
        }
        if self.project_scope == project_scope && !filter_changed {
            return;
        }

        self.scope_reload_after_answer_pending |= self.state.answer_in_flight;
        self.handling_task = None;
        self.project_scope = project_scope;
        self.focus_first_row_pending = true;
        self.close_detail(window, cx);
        self.confirmation = None;
        self.confirmation_focus = ConfirmationFocusState::Idle;
        self.cancel_answer_recording(cx);
        self.state.clear_for_project_scope_change();
        self.direct_decision_request_id = self.direct_decision_request_id.wrapping_add(1);
        self.direct_decision_target = None;
        self.direct_decision_projects.clear();
        self.direct_decision_loading = None;
        self.editor_decision = None;
        self.editor
            .update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
        self.sync_detail_visibility(window, cx);
        self.history.clear();
        self.history_for = None;
        self.notices.error = None;
        self.notices.toast = None;
        self.reload(false, cx);
    }

    pub(crate) fn new(
        data: &RuntimeProjectData,
        initial_filter: DecisionInboxFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_scoped(data, initial_filter, None, window, cx)
    }

    pub(crate) fn new_scoped(
        data: &RuntimeProjectData,
        initial_filter: DecisionInboxFilter,
        project_scope: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_host(data.host_data(), initial_filter, project_scope, window, cx)
    }

    pub(crate) fn new_host(
        data: RuntimeHostData,
        initial_filter: DecisionInboxFilter,
        project_scope: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::build(data, initial_filter, project_scope, window, cx);
        view._clock = Some(Self::start_clock(cx));
        view.reload(false, cx);
        cx.on_next_frame(window, Self::focus);
        view
    }

    pub(crate) fn new_inline(
        data: RuntimeHostData,
        target: (
            Option<ProjectId>,
            SeatId,
            hull_core::RunId,
            hull_core::MessageId,
            hull_core::ToolCallId,
        ),
        decision: DecisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (project, seat, run, message, call) = target;
        let mut view = Self::build(data, DecisionInboxFilter::WaitingOnYou, project, window, cx);
        view.inline = true;
        view.inline_source = Some((seat, run, message, call));
        view.state.status = InboxStatus::Ready;
        view.open_decision(project, decision, window, cx);
        view
    }

    fn build(
        data: RuntimeHostData,
        initial_filter: DecisionInboxFilter,
        project_scope: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("Write your answer"));
        let editor_focus = editor.read(cx).focus_handle(cx);
        let weak_view = cx.entity().downgrade();
        // Textarea binds Tab before key-down listeners, so move focus and answer
        // from the app's pre-dispatch interceptor while its editor owns focus.
        let editor_key_interceptor = cx.intercept_keystrokes(move |event, window, cx| {
            if !editor_focus.is_focused(window) {
                return;
            }
            let event = gpui::KeyDownEvent {
                keystroke: event.keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            };
            if named_inbox_key_action(&event, cx.try_global::<crate::keymap::KeymapState>())
                != Some(InboxKeyAction::AnswerSelected)
            {
                return;
            }
            // The view or window may already be closed.
            weak_view
                .update(cx, |this, cx| {
                    if this.handle_inbox_editor_key(&event, window, cx) {
                        cx.stop_propagation();
                    }
                })
                .ok();
        });
        let subscription = cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.state.draft = editor.read(cx).value().to_string();
                this.choice_selection = None;
                if this.state.answer_status.as_deref() == Some(answer::CHOOSE_ANSWER_HINT) {
                    this.state.answer_status = None;
                }
                this.dictation
                    .update(cx, |dictation, cx| dictation.editor_changed(cx));
                cx.notify();
            }
        });
        let mut view = Self {
            inline: false,
            inline_source: None,
            inline_refresh_pending: false,
            interrupted_decisions: HashSet::new(),
            submitted_decisions: HashMap::new(),
            pending_continuation_reads: HashMap::new(),
            continuation_read_task: None,
            focus_handle: cx.focus_handle(),
            detail_focus_handle: cx.focus_handle(),
            row_focus_handle: cx.focus_handle().tab_stop(true),
            choice_focus_handle: cx.focus_handle().tab_stop(true),
            voice_focus_handle: cx.focus_handle(),
            voice_stop_focus_handle: cx.focus_handle(),
            confirmation_group_focus: cx.focus_handle(),
            confirmation_cancel_focus: cx.focus_handle(),
            confirmation_confirm_focus: cx.focus_handle(),
            confirmation_focus: ConfirmationFocusState::Idle,
            choice_selection: None,
            choice_focus: None,
            focus_first_row_pending: false,
            list_scroll: gpui::ScrollHandle::new(),
            reveal_selected_row: Rc::new(Cell::new(false)),
            state: InboxState::default(),
            dictation: cx.new(|cx| Dictation::new(editor.clone(), &data, window, cx)),
            data,
            project_scope,
            scope_reload_after_answer_pending: false,
            editor,
            editor_decision: None,
            _editor_key_interceptor: editor_key_interceptor,
            history: Vec::new(),
            history_for: None,
            history_task: None,
            notices: Notices::default(),
            review_link_activation_pending: None,
            review_link_activation_request_id: 0,
            pending_review_url_confirmation: None,
            review_link_notice: None,
            confirmation: None,
            detail_open: false,
            detail_visible: window.bounds().size.width >= px(INBOX_DETAIL_BREAKPOINT),
            direct_decision_target: None,
            direct_decision_projects: Vec::new(),
            direct_decision_request_id: 0,
            direct_decision_loading: None,
            _editor_subscription: subscription,
            _window_bounds: None,
            window_handle: window.window_handle(),
            load_task: None,
            handling_task: None,
            answer_task: None,
            _clock: None,
        };
        view._window_bounds = Some(cx.observe_window_bounds(window, |view, window, cx| {
            view.sync_detail_visibility(window, cx)
        }));
        view.state.filter = initial_filter;
        view
    }

    fn start_clock(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        let now = Instant::now();
                        if this.notices.toast.is_some() || this.state.status == InboxStatus::Loading
                        {
                            this.notices.tick(now);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    pub(crate) fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.handling_expanded = false;
        if self
            .state
            .handling_rows
            .iter()
            .any(|row| Some(row.request.id) == self.state.selected)
        {
            self.state.select(None);
        }
        self.focus_first_row_pending = true;
        self.focus_handle.focus(window, cx);
        if window.bounds().size.width < px(INBOX_DETAIL_BREAKPOINT) {
            self.close_detail(window, cx);
        }
        if self.state.selected().is_none() {
            if let Some(id) = first_visible_decision_id(&self.state) {
                self.select(
                    id,
                    window.bounds().size.width >= px(INBOX_DETAIL_BREAKPOINT),
                    window,
                    cx,
                );
            } else {
                self.focus_handle.focus(window, cx);
            }
        }
        self.schedule_pending_row_focus(window, cx);
        cx.notify();
    }

    pub(crate) fn refresh_external(
        &mut self,
        changed_decisions: &[hull_core::DecisionId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for decision in changed_decisions {
            if let Some(project) = self.submitted_decisions.get(decision).copied() {
                self.refresh_answer_continuation(project, *decision, cx);
            }
        }
        let selected = self
            .state
            .selected()
            .filter(|snapshot| changed_decisions.contains(&snapshot.request.id))
            .cloned();
        if let Some(snapshot) = selected {
            self.reconcile_decision(&snapshot, cx);
        }
        let confirmation = self.confirmation.take();
        let changed_confirmation = confirmation
            .as_ref()
            .is_some_and(|input| changed_decisions.contains(&input.answer.decision));
        self.reload(false, cx);
        if changed_confirmation {
            self.confirmation_focus = ConfirmationFocusState::Idle;
            self.state.answer_status = Some(
                "This question changed while you were confirming. Review it before answering."
                    .into(),
            );
            self.row_focus_handle.focus(window, cx);
        } else {
            self.confirmation = confirmation;
        }
    }

    pub(crate) fn refresh_external_projects(
        &mut self,
        changed_projects: Option<&[ProjectId]>,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<bool> {
        let submitted = self.submitted_decisions.clone();
        for (decision, project) in submitted {
            if changed_projects
                .is_none_or(|projects| project.is_none_or(|id| projects.contains(&id)))
            {
                self.refresh_answer_continuation(project, decision, cx);
            }
        }
        if let Some(snapshot) = self
            .state
            .selected()
            .filter(|snapshot| {
                changed_projects.is_none_or(|projects| {
                    snapshot
                        .request
                        .scope
                        .project()
                        .is_some_and(|project| projects.contains(&project))
                })
            })
            .cloned()
        {
            self.reconcile_decision(&snapshot, cx);
        }
        if self.confirmation.take().is_some() {
            self.state.answer_status = Some(
                "This question may have changed while you were confirming. Review it before answering."
                    .into(),
            );
        }
        self.confirmation_focus = ConfirmationFocusState::Idle;
        let (completion, receiver) = oneshot::channel();
        self.reload_with_completion(false, Some(completion), cx);
        receiver
    }

    #[cfg(test)]
    pub(crate) fn contains_decision_for_test(&self, decision: hull_core::DecisionId) -> bool {
        self.state.rows.iter().any(|row| row.request.id == decision)
    }

    #[cfg(test)]
    pub(crate) fn prepare_confirmation_for_test(
        &mut self,
        decision: hull_core::DecisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(request) = self
            .state
            .rows
            .iter()
            .find(|row| row.request.id == decision)
            .map(|row| row.request.clone())
        else {
            return false;
        };
        let Some(option) = request.response_options.first() else {
            return false;
        };
        self.confirmation = Some(hull_runtime::AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision,
                expected_revision: request.revision,
                command: hull_core::CommandId::new(),
                actor: hull_core::Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option.id,
                payload: hull_core::DecisionResponsePayload::Choose {
                    value: hull_core::DecisionValue::Text(option.label.clone()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: None,
        });
        self.confirmation_focus = ConfirmationFocusState::Active;
        self.confirmation_cancel_focus.focus(window, cx);
        true
    }

    #[cfg(test)]
    pub(crate) fn confirmation_decision_for_test(&self) -> Option<hull_core::DecisionId> {
        self.confirmation
            .as_ref()
            .map(|answer| answer.answer.decision)
    }

    fn accept_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let Some(option) = snapshot.request.response_options.first() else {
            return;
        };
        if snapshot.request.response_options.len() != 1 {
            self.state.answer_status =
                Some("Choose the answer you want before accepting this question.".into());
            cx.notify();
            return;
        }
        let Some(payload) = default_accept_payload(option, &self.state.draft) else {
            self.state.answer_status =
                Some("Add an answer or choose an option before accepting this question.".into());
            cx.notify();
            return;
        };
        self.choose(option.id, payload, false, window, cx);
    }

    fn select(
        &mut self,
        id: DecisionId,
        open_detail: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.select(Some(id)) {
            self.invalidate_review_link_activation();
            self.direct_decision_request_id = self.direct_decision_request_id.wrapping_add(1);
            self.direct_decision_target = None;
            self.direct_decision_projects.clear();
            self.direct_decision_loading = None;
            self.sync_answer_editor(window, cx);
            self.choice_selection = None;
            self.detail_open = open_detail;
            self.sync_detail_visibility(window, cx);
            if open_detail {
                focus_inbox_after_selection(
                    window.bounds().size.width,
                    &self.focus_handle,
                    window,
                    cx,
                );
            } else {
                self.row_focus_handle.focus(window, cx);
            }
            self.confirmation = None;
            self.refresh_history(cx);
            if let Some(snapshot) = self.state.selected()
                && snapshot.request.state == hull_core::DecisionState::Answered
            {
                self.refresh_answer_continuation(snapshot.request.scope.project(), id, cx);
            }
            cx.notify();
        }
    }

    fn sync_answer_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_answer_recording(cx);
        self.editor_decision = self.state.selected;
        let draft = self.state.draft.clone();
        self.editor
            .update(cx, |editor, cx| editor.set_value(draft, window, cx));
    }

    fn can_retry_selected(&self) -> bool {
        self.state.can_retry_answer() || self.state.error.is_some() || self.notices.error.is_some()
    }

    pub(crate) fn open_decision(
        &mut self,
        project: Option<ProjectId>,
        id: DecisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.selected != Some(id) {
            self.invalidate_review_link_activation();
        }
        if self.state.rows.iter().any(|row| row.request.id == id) {
            self.direct_decision_request_id = self.direct_decision_request_id.wrapping_add(1);
            self.direct_decision_target = None;
            self.direct_decision_projects.clear();
            self.direct_decision_loading = None;
            self.cancel_answer_recording(cx);
            self.state.select(Some(id));
            self.detail_open = true;
            self.editor_decision = Some(id);
            self.sync_detail_visibility(window, cx);
            let draft = self.state.draft.clone();
            self.editor
                .update(cx, |editor, cx| editor.set_value(draft, window, cx));
            self.confirmation = None;
            self.refresh_history(cx);
            if self.state.selected().is_some_and(|snapshot| {
                snapshot.request.state == hull_core::DecisionState::Answered
            }) {
                self.refresh_answer_continuation(project, id, cx);
            }
        } else if self.state.begin_direct_detail(id) {
            self.direct_decision_target = Some((project, id));
            self.direct_decision_projects.clear();
            self.cancel_answer_recording(cx);
            self.detail_open = true;
            self.editor_decision = Some(id);
            self.sync_detail_visibility(window, cx);
            self.editor
                .update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
            self.confirmation = None;
            self.history.clear();
            self.history_for = None;
            self.notices.error = None;
            self.load_direct_decision(project, id, cx);
        }
        cx.notify();
    }

    pub(crate) fn invalidate_review_link_activation(&mut self) {
        self.review_link_activation_request_id =
            self.review_link_activation_request_id.wrapping_add(1);
        self.review_link_activation_pending = None;
        self.pending_review_url_confirmation = None;
        self.review_link_notice = None;
    }

    fn focus_visible_row(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .state
            .visible_rows()
            .any(|row| Some(row.request.id) == self.state.selected)
        {
            self.reveal_selected_row.set(true);
            self.row_focus_handle.focus(window, cx);
        } else {
            self.focus_handle.focus(window, cx);
        }
    }

    fn close_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.detail_open = false;
        self.invalidate_review_link_activation();
        self.sync_detail_visibility(window, cx);
    }

    fn sync_detail_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let detail_visible = self.inbox_detail_is_visible(window);
        if self.detail_visible && !detail_visible {
            self.invalidate_review_link_activation();
            if self.detail_focus_handle.contains_focused(window, cx) {
                self.focus_visible_row(window, cx);
            }
        }
        if self.detail_visible != detail_visible {
            self.detail_visible = detail_visible;
            cx.notify();
        }
    }

    pub(crate) fn set_inline_visibility(&mut self, visible: bool) {
        if self.inline {
            if self.detail_visible && !visible {
                self.invalidate_review_link_activation();
            }
            self.detail_visible = visible;
        }
    }

    fn review_link_activation_is_current(
        &self,
        request_id: u64,
        decision: DecisionId,
        link: &hull_core::ReviewLink,
    ) -> bool {
        self.review_link_activation_request_id == request_id
            && self.detail_visible
            && self.state.selected == Some(decision)
            && self.review_link_activation_pending.as_ref().is_some_and(
                |(pending_decision, pending_link)| {
                    *pending_decision == decision && pending_link == link
                },
            )
            && self.selected_review_link_is_current(decision, link)
    }

    fn selected_review_link_is_current(
        &self,
        decision: DecisionId,
        link: &hull_core::ReviewLink,
    ) -> bool {
        self.state.selected().is_some_and(|snapshot| {
            snapshot.request.id == decision
                && snapshot
                    .request
                    .review_links
                    .iter()
                    .any(|current| current == link)
        })
    }
}

impl DecisionsView {
    fn take_pending_scope_reload(&mut self) -> bool {
        std::mem::take(&mut self.scope_reload_after_answer_pending)
    }

    fn cancel_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirmation = None;
        self.confirmation_focus = ConfirmationFocusState::Idle;
        self.row_focus_handle.focus(window, cx);
        cx.notify();
    }

    fn focus_confirmation_if_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirmation_focus != ConfirmationFocusState::InitialCancelPending {
            return;
        }
        if self.confirmation.is_none() {
            self.confirmation_focus = ConfirmationFocusState::Idle;
            return;
        }
        self.confirmation_focus = ConfirmationFocusState::Active;
        self.confirmation_cancel_focus.focus(window, cx);
    }
}

fn retry_answer_status(error: &ProjectLoadError) -> &'static str {
    match error {
        ProjectLoadError::Busy => "Hull is busy. Your draft is kept.",
        ProjectLoadError::ExecutorStopped => {
            "Hull is disconnected. Reconnect before answering. Your draft is kept."
        }
        ProjectLoadError::Runtime(_) | ProjectLoadError::TaskFailed(_) => {
            "Couldn't confirm the result. Your draft is kept. Sending it again won't answer twice."
        }
    }
}

fn read_error(error: &ProjectLoadError) -> &'static str {
    match error {
        ProjectLoadError::Busy => "Hull is busy. Try again when it is ready.",
        ProjectLoadError::ExecutorStopped => "Hull is disconnected. Reconnect before answering.",
        ProjectLoadError::Runtime(_) | ProjectLoadError::TaskFailed(_) => {
            "Couldn't confirm the result. Retry is safe and won't answer twice."
        }
    }
}

async fn load_workspace_projects(
    data: &RuntimeHostData,
) -> Result<(Vec<ProjectId>, HashMap<ProjectId, String>), ProjectLoadError> {
    const PAGE_SIZE: usize = 100;
    let mut offset = 0;
    let mut projects = Vec::new();
    loop {
        let page = data.load_projects(offset, PAGE_SIZE).await?;
        projects.extend(page.projects);
        let Some(next) = page.next_offset else {
            break;
        };
        offset = next;
    }
    let names = projects
        .iter()
        .map(|project| (project.id, project.name.clone()))
        .collect();
    Ok((
        projects.into_iter().map(|project| project.id).collect(),
        names,
    ))
}

async fn load_project_seat_names(
    data: &RuntimeHostData,
    projects: impl IntoIterator<Item = ProjectId>,
) -> HashMap<(ProjectId, SeatId), String> {
    let projects = projects.into_iter().collect::<HashSet<_>>();
    let mut names = HashMap::new();
    for project in projects {
        let selection = ProjectSelection::new(project, CommandId::new());
        if let Ok(snapshot) = data
            .for_project(project, "")
            .load_project(selection)
            .await
            .result
        {
            names.extend(
                snapshot
                    .seats
                    .into_iter()
                    .map(|seat| ((project, seat.seat), seat.display_name)),
            );
        }
    }
    names
}

fn seat_name(
    project: Option<ProjectId>,
    seat: SeatId,
    names: &HashMap<(ProjectId, SeatId), String>,
) -> &str {
    match project {
        Some(project) => names
            .get(&(project, seat))
            .map_or("Unknown seat", String::as_str),
        None => "Hull",
    }
}

impl DecisionsView {
    fn schedule_pending_row_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_first_row_pending {
            return;
        }
        if !self.focus_handle.contains_focused(window, cx) {
            self.focus_first_row_pending = false;
            return;
        }
        if first_visible_decision_id(&self.state).is_some() {
            self.focus_first_row_pending = false;
            cx.on_next_frame(window, |view, window, cx| {
                if view.focus_handle.contains_focused(window, cx) {
                    view.row_focus_handle.focus(window, cx);
                }
            });
        } else if self.state.status != InboxStatus::Loading {
            self.focus_first_row_pending = false;
        }
    }
}

fn continuation_wake(
    payload: &DecisionResponsePayload,
    resumes_pinned_work: bool,
) -> Option<WakeId> {
    (resumes_pinned_work || matches!(payload, DecisionResponsePayload::ResolveBlock { .. }))
        .then(WakeId::new)
}

fn requires_answer_confirmation(payload: &DecisionResponsePayload, confirmed: bool) -> bool {
    matches!(payload, DecisionResponsePayload::Approve) && !confirmed
}

fn focus_inbox_after_selection(
    width: gpui::Pixels,
    focus_handle: &FocusHandle,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    if width < px(INBOX_DETAIL_BREAKPOINT) {
        focus_handle.focus(window, cx);
    }
}

fn first_visible_decision_id(state: &InboxState) -> Option<DecisionId> {
    state.visible_rows().next().map(|row| row.request.id)
}

fn inbox_query_project_ids(
    authorized_projects: &[ProjectId],
    project_scope: Option<ProjectId>,
) -> Vec<ProjectId> {
    match project_scope {
        Some(project) if authorized_projects.contains(&project) => vec![project],
        Some(_) => Vec::new(),
        None => authorized_projects.to_vec(),
    }
}
