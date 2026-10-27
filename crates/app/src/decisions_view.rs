//! Native inbox. Presentation is disposable, every answer goes through Runtime.
mod detail;
pub(crate) mod presentation;
mod proposal;
#[cfg(test)]
use presentation::option_button_label;
#[cfg(test)]
#[path = "decisions_view/tests.rs"]
mod tests;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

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
    DecisionOptionId, DecisionResponseKind, DecisionResponsePayload, DecisionValue,
    EvidenceEpisode, EvidenceTrust, ModelProposalContent, ModelProposalStatus, ProjectId, SeatId,
    Timestamp, UserModelProposal, UserModelProposalId, WakeId,
};
use hull_runtime::TransitionDecisionProposalInput;
use hull_runtime::{AnswerDecisionInput, DecisionInboxFilter, ProposalTerminalTransition};

use crate::{
    decisions::{InboxState, InboxStatus},
    hull_row::HullRow,
    notices::Notices,
    shell::runtime_data::{
        AnswerSubmissionError, ProjectLoadError, ProjectSelection, ProposalTransitionError,
        RuntimeProjectData,
    },
    theme::{
        BODY_SIZE, CONTROL_RADIUS, INBOX_ANSWER_INPUT_HEIGHT, INBOX_DECISION_ROW_HEIGHT,
        INBOX_DETAIL_BREAKPOINT, INBOX_LIST_MIN_WIDTH, INBOX_LIST_WIDTH,
        INBOX_SKELETON_LINE_HEIGHT, INBOX_SKELETON_ROW_HEIGHT, LABEL_SIZE, LIST_ROW_HEIGHT,
        META_SIZE, PAGE_TITLE_LINE, PAGE_TITLE_SIZE, TITLE_SIZE, Theme, spacing,
    },
};

actions!(hull_inbox, [ShowInbox]);
const INBOX_TAB_ORDER: [&str; 4] = ["Waiting on you", "Elsewhere", "Answered", "Refresh"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InboxKeyAction {
    CloseDetail,
    MoveSelection(isize),
    Snooze,
    AcceptSelected,
    AnswerSelected,
    RejectSelected,
    Retry,
    Unhandled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InboxTabTarget {
    Row,
    Choices,
    Editor,
    Unhandled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InboxFocusStop {
    Row,
    Choices,
    Editor,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InboxKeyRoute {
    AnswerManual,
    AnswerChoice,
    Action(InboxKeyAction),
    LocalChoice,
    Fallback,
    PassThrough,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InboxKeyInputState {
    Plain,
    Modified,
    Held,
}

#[derive(Clone, Copy, Debug)]
struct InboxKeyRoutingContext {
    named_action: Option<InboxKeyAction>,
    focus: InboxFocusStop,
    input_state: InboxKeyInputState,
    detail_open: bool,
    proposal_actionable: bool,
    key_is_digit_choice: bool,
}

fn inbox_key_route(context: InboxKeyRoutingContext) -> InboxKeyRoute {
    let InboxKeyRoutingContext {
        named_action,
        focus,
        input_state,
        detail_open,
        proposal_actionable,
        key_is_digit_choice,
    } = context;
    if named_action == Some(InboxKeyAction::AnswerSelected) {
        return if focus == InboxFocusStop::Editor {
            InboxKeyRoute::AnswerManual
        } else {
            InboxKeyRoute::AnswerChoice
        };
    }
    if focus == InboxFocusStop::Editor {
        return InboxKeyRoute::PassThrough;
    }
    if named_action == Some(InboxKeyAction::Snooze) {
        return InboxKeyRoute::Action(InboxKeyAction::Snooze);
    }
    if let Some(action @ InboxKeyAction::MoveSelection(_)) = named_action
        && focus != InboxFocusStop::Choices
    {
        return InboxKeyRoute::Action(action);
    }
    if let Some(
        action @ (InboxKeyAction::AcceptSelected
        | InboxKeyAction::RejectSelected
        | InboxKeyAction::Retry),
    ) = named_action
        && proposal_actionable
    {
        return InboxKeyRoute::Action(action);
    }
    if input_state != InboxKeyInputState::Plain {
        return InboxKeyRoute::PassThrough;
    }
    if detail_open
        && (focus == InboxFocusStop::Choices
            || (focus == InboxFocusStop::Row && key_is_digit_choice))
    {
        return InboxKeyRoute::LocalChoice;
    }
    named_action.map_or(InboxKeyRoute::Fallback, InboxKeyRoute::Action)
}

fn inbox_tab_target(reverse: bool, current: InboxFocusStop, has_choices: bool) -> InboxTabTarget {
    match (reverse, current, has_choices) {
        (true, InboxFocusStop::Editor, true) | (false, InboxFocusStop::Row, true) => {
            InboxTabTarget::Choices
        }
        (true, InboxFocusStop::Editor, false) | (true, InboxFocusStop::Choices, _) => {
            InboxTabTarget::Row
        }
        (false, InboxFocusStop::Row, false) | (false, InboxFocusStop::Choices, _) => {
            InboxTabTarget::Editor
        }
        (false, InboxFocusStop::Editor, _) => InboxTabTarget::Row,
        _ => InboxTabTarget::Unhandled,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum InboxActionAvailability {
    #[default]
    Unavailable,
    Available,
}

#[derive(Clone, Copy, Debug, Default)]
struct InboxKeyContext {
    detail_open: bool,
    can_snooze: bool,
    proposal_action: InboxActionAvailability,
    retry: InboxActionAvailability,
}

fn inbox_key_action(key: &str, context: InboxKeyContext) -> InboxKeyAction {
    match key.to_ascii_lowercase().as_str() {
        "escape" if context.detail_open => InboxKeyAction::CloseDetail,
        "j" | "down" => InboxKeyAction::MoveSelection(1),
        "k" | "up" => InboxKeyAction::MoveSelection(-1),
        "h" if context.can_snooze => InboxKeyAction::Snooze,
        "enter" if context.proposal_action == InboxActionAvailability::Available => {
            InboxKeyAction::AcceptSelected
        }
        "x" if context.proposal_action == InboxActionAvailability::Available => {
            InboxKeyAction::RejectSelected
        }
        "r" if context.retry == InboxActionAvailability::Available => InboxKeyAction::Retry,
        _ => InboxKeyAction::Unhandled,
    }
}

fn named_inbox_key_action(
    event: &gpui::KeyDownEvent,
    keymap: Option<&crate::keymap::KeymapState>,
) -> Option<InboxKeyAction> {
    let keymap = keymap?;
    [
        (
            crate::keymap::ActionId::AcceptInbox,
            InboxKeyAction::AcceptSelected,
        ),
        (
            crate::keymap::ActionId::AnswerInbox,
            InboxKeyAction::AnswerSelected,
        ),
        (
            crate::keymap::ActionId::NextInbox,
            InboxKeyAction::MoveSelection(1),
        ),
        (
            crate::keymap::ActionId::PreviousInbox,
            InboxKeyAction::MoveSelection(-1),
        ),
        (crate::keymap::ActionId::SnoozeInbox, InboxKeyAction::Snooze),
    ]
    .into_iter()
    .find_map(|(id, action)| crate::keymap::matches_state(event, id, keymap).then_some(action))
}

fn proposal_action_is_available(
    can_answer: bool,
    transition_pending: bool,
    transition_in_flight: bool,
) -> bool {
    can_answer && !transition_pending && !transition_in_flight
}

pub(crate) struct InboxCountInvalidated {
    pub snoozed_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureRetryInjection {
    Disabled,
    Armed,
    Injected,
}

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

pub(crate) struct DecisionsView {
    focus_handle: FocusHandle,
    row_focus_handle: FocusHandle,
    choice_focus_handle: FocusHandle,
    confirmation_group_focus: FocusHandle,
    confirmation_cancel_focus: FocusHandle,
    confirmation_confirm_focus: FocusHandle,
    confirmation_focus: ConfirmationFocusState,
    choice_selection: Option<(DecisionId, usize)>,
    focus_first_row_pending: bool,
    state: InboxState,
    data: RuntimeProjectData,
    editor: Entity<TextareaState>,
    editor_decision: Option<DecisionId>,
    _editor_key_interceptor: Subscription,
    history: Vec<String>,
    history_for: Option<DecisionId>,
    history_task: Option<Task<()>>,
    notices: Notices,
    confirmation: Option<AnswerDecisionInput>,
    detail_open: bool,
    snoozed_toast: Option<DecisionId>,
    pending_decision: Option<DecisionId>,
    _editor_subscription: Subscription,
    load_task: Option<Task<()>>,
    answer_task: Option<Task<()>>,
    proposal_evidence: HashMap<(DecisionId, UserModelProposalId), Vec<EvidenceEpisode>>,
    proposal_evidence_errors: HashMap<(DecisionId, UserModelProposalId), &'static str>,
    proposal_transition: Option<TransitionDecisionProposalInput>,
    proposal_transition_in_flight: bool,
    capture_retry_injection: CaptureRetryInjection,
    _clock: Task<()>,
}

impl gpui::EventEmitter<InboxCountInvalidated> for DecisionsView {}

impl DecisionsView {
    pub(crate) fn new(
        data: RuntimeProjectData,
        initial_filter: DecisionInboxFilter,
        capture_retry_proposal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let row_focus_handle = cx.focus_handle().tab_stop(true);
        let choice_focus_handle = cx.focus_handle().tab_stop(true);
        let confirmation_group_focus = cx.focus_handle();
        let confirmation_cancel_focus = cx.focus_handle();
        let confirmation_confirm_focus = cx.focus_handle();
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
            let is_editor_command = event.keystroke.key.eq_ignore_ascii_case("tab")
                || named_inbox_key_action(&event, cx.try_global::<crate::keymap::KeymapState>())
                    == Some(InboxKeyAction::AnswerSelected);
            if !is_editor_command {
                return;
            }
            let _ = weak_view.update(cx, |this, cx| {
                if this.handle_inbox_editor_key(&event, window, cx) {
                    cx.stop_propagation();
                }
            });
        });
        let subscription = cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.state.draft = editor.read(cx).value().to_string();
                cx.notify();
            }
        });
        let clock = cx.spawn(async move |this, cx| {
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
                            if this.notices.toast.is_none() {
                                this.snoozed_toast = None;
                            }
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut view = Self {
            focus_handle,
            row_focus_handle,
            choice_focus_handle,
            confirmation_group_focus,
            confirmation_cancel_focus,
            confirmation_confirm_focus,
            confirmation_focus: ConfirmationFocusState::Idle,
            choice_selection: None,
            focus_first_row_pending: false,
            state: InboxState::default(),
            data,
            editor,
            editor_decision: None,
            _editor_key_interceptor: editor_key_interceptor,
            history: Vec::new(),
            history_for: None,
            history_task: None,
            notices: Notices::default(),
            confirmation: None,
            detail_open: false,
            snoozed_toast: None,
            pending_decision: None,
            _editor_subscription: subscription,
            load_task: None,
            answer_task: None,
            proposal_evidence: HashMap::new(),
            proposal_evidence_errors: HashMap::new(),
            proposal_transition: None,
            proposal_transition_in_flight: false,
            capture_retry_injection: if capture_retry_proposal {
                CaptureRetryInjection::Armed
            } else {
                CaptureRetryInjection::Disabled
            },
            _clock: clock,
        };
        view.state.filter = initial_filter;
        view.reload(false, cx);
        cx.on_next_frame(window, Self::focus);
        view
    }

    pub(crate) fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_first_row_pending = true;
        if window.bounds().size.width < px(INBOX_DETAIL_BREAKPOINT) {
            self.detail_open = false;
        }
        if self.state.selected().is_none() {
            if let Some(id) = first_visible_decision_id(&self.state) {
                self.state.select(Some(id));
            } else {
                self.focus_handle.focus(window, cx);
            }
        }
        cx.notify();
    }

    fn reload(&mut self, append: bool, cx: &mut Context<Self>) {
        self.confirmation = None;
        let cursor = if append {
            self.state.next.clone()
        } else {
            None
        };
        let request = self.state.begin_load(self.state.filter);
        let filter = self.state.filter;
        let data = self.data.clone();
        let existing_projects = self.state.authorized_projects.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let projects = if append {
                Ok((existing_projects, HashMap::new()))
            } else {
                load_workspace_projects(&data).await
            };
            let (ids, project_names) = match projects {
                Ok((ids, names)) => (ids, names),
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        let _ = this.state.finish_load(
                            request,
                            Err(read_error(&error).to_owned()),
                            append,
                        );
                        this.state.inbox_count = crate::decisions::InboxCountState::Failed;
                        cx.notify();
                    });
                    return;
                }
            };
            let result = data.load_inbox(request, ids.clone(), filter, cursor).await;
            let seat_names = match result.result.as_ref() {
                Ok(page) => {
                    load_project_seat_names(
                        &data,
                        page.decisions
                            .iter()
                            .map(|decision| decision.request.scope.project()),
                    )
                    .await
                }
                Err(_) => HashMap::new(),
            };
            let count = if append {
                None
            } else {
                Some(data.load_inbox_count(ids.clone()).await)
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(count) = count {
                    this.state.set_project_names(project_names);
                    this.state.set_authorized_projects(ids);
                    this.state.inbox_count = count.result.map_or(
                        crate::decisions::InboxCountState::Failed,
                        crate::decisions::InboxCountState::Ready,
                    );
                    this.state.seat_names = seat_names;
                } else {
                    this.state.seat_names.extend(seat_names);
                }
                let disconnected = matches!(&result.result, Err(ProjectLoadError::ExecutorStopped));
                let accepted = this.state.finish_load(
                    result.request,
                    result.result.map_err(|e| read_error(&e).to_owned()),
                    append,
                );
                if !accepted {
                    return;
                }
                if let Some(id) = this.pending_decision {
                    if this.state.rows.iter().any(|row| row.request.id == id) {
                        this.pending_decision = None;
                        this.state.select(Some(id));
                        this.detail_open = true;
                        this.editor_decision = None;
                        this.refresh_history(cx);
                    } else if this.state.next.is_some() {
                        this.reload(true, cx);
                    } else {
                        this.pending_decision = None;
                    }
                }
                this.refresh_proposal_evidence(cx);
                this.notices.disconnected = disconnected;
                if disconnected {
                    this.state.status = InboxStatus::Disconnected;
                }
                this.refresh_history(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn snooze_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.state.snooze_selected() {
            self.snoozed_toast = Some(id);
            self.confirmation = None;
            self.notices.confirm_action(
                "Snoozed for this session. It returns on restart.",
                Instant::now(),
            );
            cx.emit(InboxCountInvalidated {
                snoozed_count: self.state.snoozed.len(),
            });
            cx.notify();
        }
    }

    fn undo_snooze(&mut self, id: DecisionId, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.undo_snooze(id) {
            self.snoozed_toast = None;
            self.notices.toast = None;
            self.select(id, window, cx);
            cx.emit(InboxCountInvalidated {
                snoozed_count: self.state.snoozed.len(),
            });
            cx.notify();
        }
    }

    fn accept_selected(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        if let Some(proposal) = snapshot.model_proposal.as_ref()
            && matches!(&proposal.status, ModelProposalStatus::Proposed)
            && proposal.request_revision == snapshot.request.revision
        {
            let proposal = proposal.clone();
            self.accept_model_proposal(&proposal, cx);
            return;
        }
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
        self.choose(option.id, payload, false, cx);
    }

    fn handle_inbox_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.handle_inbox_key_at_focus(event, None, window, cx)
    }

    pub(super) fn handle_inbox_editor_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.handle_inbox_key_at_focus(event, Some(InboxFocusStop::Editor), window, cx)
    }

    fn handle_inbox_key_at_focus(
        &mut self,
        event: &gpui::KeyDownEvent,
        forced_focus: Option<InboxFocusStop>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.handle_confirmation_key(event, window, cx) {
            return true;
        }
        let keymap = cx.try_global::<crate::keymap::KeymapState>();
        let named_action = named_inbox_key_action(event, keymap);
        let key = event.keystroke.key.to_ascii_lowercase();
        let editor_focused = self.editor.read(cx).focus_handle(cx).is_focused(window);
        let choice_focused = self.choice_focus_handle.is_focused(window);
        let row_focused = self.row_focus_handle.is_focused(window);
        let focus = forced_focus.unwrap_or(if editor_focused {
            InboxFocusStop::Editor
        } else if choice_focused {
            InboxFocusStop::Choices
        } else if row_focused {
            InboxFocusStop::Row
        } else {
            InboxFocusStop::Other
        });
        if self.handle_inbox_tab_key(event, focus, window, cx) {
            return true;
        }
        let route = inbox_key_route(InboxKeyRoutingContext {
            named_action,
            focus,
            input_state: if event.is_held {
                InboxKeyInputState::Held
            } else if event.keystroke.modifiers.platform
                || event.keystroke.modifiers.control
                || event.keystroke.modifiers.alt
                || event.keystroke.modifiers.shift
            {
                InboxKeyInputState::Modified
            } else {
                InboxKeyInputState::Plain
            },
            detail_open: self.detail_open,
            proposal_actionable: self.current_proposal_is_actionable(),
            key_is_digit_choice: matches!(key.as_str(), "1" | "2"),
        });
        match route {
            InboxKeyRoute::AnswerManual => {
                self.answer_manual_draft(cx);
                window.prevent_default();
                true
            }
            InboxKeyRoute::AnswerChoice => {
                self.answer_selected_choice(cx);
                window.prevent_default();
                true
            }
            InboxKeyRoute::Action(action) => self.dispatch_inbox_action(action, window, cx),
            InboxKeyRoute::LocalChoice => detail::handle_choice_key(self, event, window, cx),
            InboxKeyRoute::PassThrough => false,
            InboxKeyRoute::Fallback => {
                let context = InboxKeyContext {
                    detail_open: self.detail_open,
                    can_snooze: self.state.can_answer(),
                    proposal_action: if self.current_proposal_is_actionable() {
                        InboxActionAvailability::Available
                    } else {
                        InboxActionAvailability::Unavailable
                    },
                    retry: if self.can_retry_selected() {
                        InboxActionAvailability::Available
                    } else {
                        InboxActionAvailability::Unavailable
                    },
                };
                let action = if matches!(key.as_str(), "j" | "k" | "h" | "enter") {
                    InboxKeyAction::Unhandled
                } else {
                    inbox_key_action(&key, context)
                };
                self.dispatch_inbox_action(action, window, cx)
            }
        }
    }

    fn dispatch_inbox_action(
        &mut self,
        action: InboxKeyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match action {
            InboxKeyAction::CloseDetail => {
                self.detail_open = false;
                cx.notify();
                window.prevent_default();
                true
            }
            InboxKeyAction::MoveSelection(direction) => {
                if let Some(id) = self.state.move_selection(direction) {
                    self.select(id, window, cx);
                }
                window.prevent_default();
                true
            }
            InboxKeyAction::Snooze => {
                self.snooze_selected(cx);
                window.prevent_default();
                true
            }
            InboxKeyAction::AcceptSelected => {
                self.accept_selected(cx);
                window.prevent_default();
                true
            }
            InboxKeyAction::AnswerSelected => {
                if self.detail_open {
                    self.answer_selected_choice(cx);
                }
                window.prevent_default();
                true
            }
            InboxKeyAction::RejectSelected => {
                self.reject_model_proposal(cx);
                window.prevent_default();
                true
            }
            InboxKeyAction::Retry => {
                self.retry(cx);
                window.prevent_default();
                true
            }
            InboxKeyAction::Unhandled => false,
        }
    }

    fn handle_confirmation_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(input) = self.confirmation.as_ref() else {
            return false;
        };
        let focus = if self.confirmation_cancel_focus.is_focused(window) {
            ConfirmationButtonFocus::Cancel
        } else if self.confirmation_confirm_focus.is_focused(window) {
            ConfirmationButtonFocus::Approve
        } else {
            ConfirmationButtonFocus::None
        };
        let action = confirmation_key_action(
            &event.keystroke.key.to_ascii_lowercase(),
            event.is_held,
            event.keystroke.modifiers.shift,
            focus,
        );
        match action {
            ConfirmationKeyAction::Cancel => self.cancel_confirmation(window, cx),
            ConfirmationKeyAction::Confirm => self.begin_submission(input.clone(), cx),
            ConfirmationKeyAction::FocusNext | ConfirmationKeyAction::FocusPrevious => {
                crate::focus_trap::cycle_focus_within(
                    &self.confirmation_group_focus,
                    &self.confirmation_cancel_focus,
                    action == ConfirmationKeyAction::FocusPrevious,
                    window,
                    cx,
                );
            }
            ConfirmationKeyAction::Swallow => {}
        }
        window.prevent_default();
        true
    }

    // Follow the standard macOS form-navigation convention: Tab advances and
    // Shift-Tab returns through the selected row, choices, and answer editor.
    fn handle_inbox_tab_key(
        &self,
        event: &gpui::KeyDownEvent,
        current: InboxFocusStop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.detail_open || event.is_held || !event.keystroke.key.eq_ignore_ascii_case("tab") {
            return false;
        }
        let choice_focused = self.choice_focus_handle.is_focused(window);
        let row_focused = self.row_focus_handle.is_focused(window);
        let has_choices = self.state.selected().is_some_and(|snapshot| {
            !detail::answer_choices(&snapshot.request, &self.state.draft).is_empty()
        });
        let current = if current != InboxFocusStop::Editor && choice_focused {
            InboxFocusStop::Choices
        } else if current != InboxFocusStop::Editor && row_focused {
            InboxFocusStop::Row
        } else if current != InboxFocusStop::Editor {
            InboxFocusStop::Other
        } else {
            current
        };
        let target = inbox_tab_target(event.keystroke.modifiers.shift, current, has_choices);
        match target {
            InboxTabTarget::Row => self.row_focus_handle.focus(window, cx),
            InboxTabTarget::Choices => self.choice_focus_handle.focus(window, cx),
            InboxTabTarget::Editor => self.editor.read(cx).focus_handle(cx).focus(window, cx),
            InboxTabTarget::Unhandled => return false,
        }
        window.prevent_default();
        cx.notify();
        true
    }

    fn select(&mut self, id: DecisionId, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.select(Some(id)) {
            self.choice_selection = Some((id, 0));
            self.detail_open = true;
            self.editor_decision = Some(id);
            focus_inbox_after_selection(window.bounds().size.width, &self.focus_handle, window, cx);
            self.confirmation = None;
            let draft = self.state.draft.clone();
            self.editor
                .update(cx, |editor, cx| editor.set_value(draft, window, cx));
            self.refresh_history(cx);
            self.refresh_proposal_evidence(cx);
            cx.notify();
        }
    }

    fn current_proposal_is_actionable(&self) -> bool {
        proposal_action_is_available(
            self.state.can_answer(),
            self.proposal_transition.is_some(),
            self.proposal_transition_in_flight,
        ) && self.state.selected().is_some_and(|snapshot| {
            snapshot.model_proposal.as_ref().is_some_and(|proposal| {
                matches!(&proposal.status, ModelProposalStatus::Proposed)
                    && proposal.request_revision == snapshot.request.revision
            })
        })
    }

    fn can_retry_selected(&self) -> bool {
        self.state.can_retry_answer()
            || self.proposal_transition.is_some()
            || self.state.error.is_some()
            || self.notices.error.is_some()
            || self.state.selected().is_some_and(|snapshot| {
                snapshot.model_proposal.as_ref().is_some_and(|proposal| {
                    self.proposal_evidence_errors
                        .contains_key(&(snapshot.request.id, proposal.id))
                })
            })
    }

    pub(crate) fn open_decision(&mut self, id: DecisionId, cx: &mut Context<Self>) {
        self.pending_decision = Some(id);
        if self.state.rows.iter().any(|row| row.request.id == id) {
            self.pending_decision = None;
            self.state.select(Some(id));
            self.detail_open = true;
            self.editor_decision = None;
            self.confirmation = None;
            self.refresh_history(cx);
            self.refresh_proposal_evidence(cx);
        }
        cx.notify();
    }

    fn refresh_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        let Some(selected) = self.state.selected() else {
            return;
        };
        let id = selected.request.id;
        let project = selected.request.scope.project();
        let has_terminal_proposal = selected.model_proposal.as_ref().is_some_and(|proposal| {
            matches!(
                &proposal.status,
                ModelProposalStatus::Accepted { .. } | ModelProposalStatus::Rejected { .. }
            )
        });
        self.history_for = Some(id);
        let projects = self.state.authorized_projects.clone();
        let data = self.data.clone();
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let history = data
                .load_decision_history(projects.clone(), project, id, None)
                .await;
            let outbox = data.load_decision_notifications(projects, None).await;
            let _ = this.update(cx, |this, cx| {
                if this.state.selected != Some(id) || this.history_for != Some(id) {
                    return;
                }
                match history {
                    Ok(page) => {
                        this.notices.error = None;
                        this.history = page
                            .events
                            .iter()
                            .filter_map(|event| {
                                let label = match &event.event {
                                    hull_core::DomainEvent::DecisionCreated { .. } => {
                                        "Question opened"
                                    }
                                    hull_core::DomainEvent::DecisionRouteAdvanced { .. } => {
                                        "Question routed"
                                    }
                                    hull_core::DomainEvent::DecisionAnswered {
                                        snapshot,
                                        answer,
                                    } => {
                                        if has_terminal_proposal {
                                            return None;
                                        }
                                        let option = snapshot
                                            .request
                                            .response_options
                                            .iter()
                                            .find(|option| option.id == answer.selected_option)
                                            .map_or("Answer", |option| option.label.as_str());
                                        return Some(format!(
                                            "Answered · {option} · {}",
                                            event
                                                .occurred_at
                                                .as_utc()
                                                .with_timezone(&chrono::Local)
                                                .format("%b %e, %-I:%M %p")
                                        ));
                                    }
                                    hull_core::DomainEvent::DecisionCancelled { .. } => {
                                        "Question cancelled"
                                    }
                                    _ => return None,
                                };
                                Some(format!(
                                    "{label} · {}",
                                    event
                                        .occurred_at
                                        .as_utc()
                                        .with_timezone(&chrono::Local)
                                        .format("%b %e, %-I:%M %p")
                                ))
                            })
                            .collect();
                    }
                    Err(error) => {
                        this.notices.error =
                            Some(format!("Couldn't load history. {}", read_error(&error)));
                    }
                }
                if let Ok(page) = outbox
                    && page.notifications.iter().any(|notification| {
                        notification.decision == id
                            && notification.eligibility
                                == hull_runtime::DecisionNotificationEligibility::HeldByHumanControl
                    })
                {
                    this.history
                        .push("Notification held by human control".into());
                }
                cx.notify();
            });
        }));
    }

    fn refresh_proposal_evidence(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let Some(proposal) = snapshot.model_proposal.as_ref() else {
            return;
        };
        let ModelProposalContent::Suggested(answer) = &proposal.content else {
            return;
        };
        let decision = snapshot.request.id;
        if self
            .proposal_evidence
            .contains_key(&(decision, proposal.id))
            || self
                .proposal_evidence_errors
                .contains_key(&(decision, proposal.id))
        {
            return;
        }
        let model = proposal.model;
        let scope = proposal.scope.clone();
        let ids = answer.evidence.clone();
        let proposal_id = proposal.id;
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let result = data.load_proposal_evidence(model, scope, ids).await.result;
            let _ = this.update(cx, |this, cx| {
                if this.state.selected != Some(decision)
                    || this
                        .state
                        .selected()
                        .and_then(|row| row.model_proposal.as_ref())
                        .map(|p| p.id)
                        != Some(proposal_id)
                {
                    return;
                }
                match result {
                    Ok(evidence) => {
                        this.proposal_evidence
                            .insert((decision, proposal_id), evidence);
                    }
                    Err(error) => {
                        this.proposal_evidence_errors
                            .insert((decision, proposal_id), read_error(&error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn accept_model_proposal(&mut self, proposal: &UserModelProposal, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let ModelProposalContent::Suggested(answer) = &proposal.content else {
            return;
        };
        if proposal.request_revision != snapshot.request.revision || !self.state.can_answer() {
            return;
        }
        let input = AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: snapshot.request.id,
                expected_revision: proposal.request_revision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: answer.option,
                payload: answer.payload.clone(),
                proposal: None,
                model_proposal: Some(proposal.pin()),
                note: None,
            },
            fence: None,
            continuation_wake: continuation_wake(&answer.payload),
        };
        self.begin_submission(input, cx);
    }

    fn reject_model_proposal(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let Some(proposal) = snapshot.model_proposal.as_ref() else {
            return;
        };
        if !self.state.can_answer() || !matches!(&proposal.status, ModelProposalStatus::Proposed) {
            return;
        }
        self.proposal_transition = Some(TransitionDecisionProposalInput {
            command_id: CommandId::new(),
            decision: snapshot.request.id,
            expected_request_revision: proposal.request_revision,
            expected_proposal: proposal.pin(),
            at: Timestamp::now(),
            transition: ProposalTerminalTransition::Reject,
        });
        self.submit_proposal_transition(cx);
    }

    fn submit_proposal_transition(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.proposal_transition.clone() else {
            return;
        };
        if self.proposal_transition_in_flight {
            return;
        }
        self.proposal_transition_in_flight = true;
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let result = data.transition_model_proposal(input).await;
            let _ = this.update(cx, |this, cx| {
                this.proposal_transition_in_flight = false;
                // Capture-only fault injection: the store commits once, then the UI sees an
                // unknown result so the existing Retry path can be captured. Retrying reuses
                // the same command ID and therefore resolves the committed transition safely.
                let result = if this.capture_retry_injection == CaptureRetryInjection::Armed
                    && result.is_ok()
                {
                    this.capture_retry_injection = CaptureRetryInjection::Injected;
                    Err(ProposalTransitionError::Retry(ProjectLoadError::from(
                        hull_runtime::RuntimeError::ShuttingDown,
                    )))
                } else {
                    result
                };
                match result {
                    Ok(_) => {
                        this.proposal_transition = None;
                        this.state.answer_status = None;
                        this.reload(false, cx);
                    }
                    Err(ProposalTransitionError::Stale) => {
                        this.proposal_transition = None;
                        this.state.answer_status =
                            Some("Suggestion is out of date. Review the updated question.".into());
                        this.reload(false, cx);
                    }
                    Err(ProposalTransitionError::Retry(error)) => {
                        this.state.answer_status = Some(read_error(&error).to_owned());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose(
        &mut self,
        option: DecisionOptionId,
        payload: DecisionResponsePayload,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(selected) = self.state.selected() else {
            return;
        };
        let continuation_wake = continuation_wake(&payload);
        let input = AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: selected.request.id,
                expected_revision: selected.request.revision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: option,
                payload,
                proposal: None,
                model_proposal: None,
                note: None,
            },
            fence: None,
            continuation_wake,
        };
        if requires_answer_confirmation(&input.answer.payload, confirmed) {
            self.confirmation = Some(input);
            self.confirmation_focus = ConfirmationFocusState::InitialCancelPending;
            cx.notify();
            return;
        }
        self.begin_submission(input, cx);
    }

    fn answer_manual_draft(&mut self, cx: &mut Context<Self>) {
        if self.state.draft.trim().is_empty() {
            self.answer_selected_choice(cx);
            return;
        }
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let Some((option, payload)) = manual_answer_payload(&snapshot.request, &self.state.draft)
        else {
            self.state.answer_status =
                Some("Add an answer or choose an option before accepting this question.".into());
            cx.notify();
            return;
        };
        self.choose(option, payload, false, cx);
    }

    fn answer_footer(&mut self, cx: &mut Context<Self>) {
        if self.state.draft.trim().is_empty() {
            self.answer_selected_choice(cx);
        } else {
            self.answer_manual_draft(cx);
        }
    }

    fn answer_selected_choice(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let choices = detail::answer_choices(&snapshot.request, "");
        let index = self
            .choice_selection
            .filter(|(id, _)| *id == snapshot.request.id)
            .map_or(0, |(_, index)| index.min(choices.len().saturating_sub(1)));
        if let Some((option, payload, _)) = choices.get(index) {
            self.choose(*option, payload.clone(), false, cx);
        }
    }

    fn begin_submission(&mut self, input: AnswerDecisionInput, cx: &mut Context<Self>) {
        if self.state.begin_answer(input.clone()) {
            self.confirmation = None;
            self.confirmation_focus = ConfirmationFocusState::Idle;
            self.submit(input, cx);
        } else {
            self.state.error =
                Some("Check the answer against this question's limits. Your draft is kept.".into());
            cx.notify();
        }
    }

    fn submit(&mut self, input: AnswerDecisionInput, cx: &mut Context<Self>) {
        let command = input.answer.command;
        let data = self.data.clone();
        self.answer_task = Some(cx.spawn(async move |this, cx| {
            let result = data.answer_decision(input).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.state.finish_answer(command, Ok(()));
                        this.notices
                            .confirm_action("Answer recorded", Instant::now());
                        cx.emit(InboxCountInvalidated {
                            snoozed_count: this.state.snoozed.len(),
                        });
                        this.reload(false, cx);
                    }
                    Err(AnswerSubmissionError::Rejected(reason)) => {
                        if this.state.finish_rejected_answer(command, reason) {
                            this.reload(false, cx);
                        }
                    }
                    Err(AnswerSubmissionError::RetrySameCommand(error)) => {
                        this.state.finish_answer(
                            command,
                            Err(format!("{}. Your draft is kept.", read_error(&error))),
                        );
                        if matches!(error, ProjectLoadError::ExecutorStopped) {
                            this.notices.disconnected = true;
                            this.state.status = InboxStatus::Disconnected;
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if self.proposal_transition.is_some() {
            self.submit_proposal_transition(cx);
        } else if let Some(input) = self.state.retry_answer() {
            self.submit(input, cx);
        } else if let Some(key) = self.state.selected().and_then(|snapshot| {
            snapshot
                .model_proposal
                .as_ref()
                .map(|proposal| (snapshot.request.id, proposal.id))
        }) && self.proposal_evidence_errors.remove(&key).is_some()
        {
            self.reload(false, cx);
        } else {
            self.reload(false, cx);
        }
    }
}

impl DecisionsView {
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
        self.confirmation_focus = ConfirmationFocusState::Active;
        self.confirmation_cancel_focus.focus(window, cx);
    }
}

fn read_error(error: &ProjectLoadError) -> &'static str {
    match error {
        ProjectLoadError::Busy => "Runtime is busy. Try again when it is ready.",
        ProjectLoadError::ExecutorStopped => "Runtime disconnected. Reconnect before answering.",
        ProjectLoadError::Runtime(_) | ProjectLoadError::TaskFailed(_) => {
            "Couldn't confirm the result. Retry is safe and won't answer twice."
        }
    }
}

async fn load_workspace_projects(
    data: &RuntimeProjectData,
) -> Result<(Vec<ProjectId>, HashMap<ProjectId, String>), ProjectLoadError> {
    const PAGE_SIZE: usize = 100;
    let mut offset = 0;
    let mut projects = Vec::new();
    loop {
        let page = data.load_projects(offset, PAGE_SIZE).await.result?;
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
    data: &RuntimeProjectData,
    projects: impl IntoIterator<Item = ProjectId>,
) -> HashMap<(ProjectId, SeatId), String> {
    let projects = projects.into_iter().collect::<HashSet<_>>();
    let mut names = HashMap::new();
    for project in projects {
        let selection = ProjectSelection::new(project, CommandId::new());
        if let Ok(snapshot) = data.load_project(selection).await.result {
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
    project: ProjectId,
    seat: SeatId,
    names: &HashMap<(ProjectId, SeatId), String>,
) -> &str {
    names
        .get(&(project, seat))
        .map_or("Unknown seat", String::as_str)
}

impl DecisionsView {
    fn schedule_pending_row_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_first_row_pending {
            return;
        }
        if first_visible_decision_id(&self.state).is_some() {
            self.focus_first_row_pending = false;
            cx.on_next_frame(window, |view, window, cx| {
                view.row_focus_handle.focus(window, cx);
            });
        } else if self.state.status != InboxStatus::Loading {
            self.focus_first_row_pending = false;
        }
    }
}

fn continuation_wake(payload: &DecisionResponsePayload) -> Option<WakeId> {
    matches!(payload, DecisionResponsePayload::ResolveBlock { .. }).then(WakeId::new)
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

fn option_payloads(
    option: &hull_core::DecisionOption,
    draft: &str,
) -> Vec<DecisionResponsePayload> {
    match option.response {
        DecisionResponseKind::Choose => {
            let allowed = option.constraints.iter().find_map(|c| {
                if let DecisionConstraint::AllowedValues(values) = c {
                    Some(values.clone())
                } else {
                    None
                }
            });
            allowed
                .unwrap_or_else(|| {
                    vec![DecisionValue::Text(if draft.is_empty() {
                        option.label.clone()
                    } else {
                        draft.to_owned()
                    })]
                })
                .into_iter()
                .map(|value| DecisionResponsePayload::Choose { value })
                .collect()
        }
        DecisionResponseKind::Approve => vec![DecisionResponsePayload::Approve],
        DecisionResponseKind::Reject => vec![DecisionResponsePayload::Reject {
            reason: (!draft.trim().is_empty()).then(|| draft.to_owned()),
        }],
        DecisionResponseKind::Defer => vec![DecisionResponsePayload::Defer { until: None }],
        DecisionResponseKind::ResolveBlock if !draft.trim().is_empty() => {
            vec![DecisionResponsePayload::ResolveBlock {
                answer: draft.to_owned(),
            }]
        }
        DecisionResponseKind::ResolveBlock => Vec::new(),
    }
}

fn footer_can_answer(
    request: &hull_core::DecisionRequest,
    draft: &str,
    proposal_actionable: bool,
    choice_selected: bool,
) -> bool {
    if !draft.trim().is_empty() {
        return manual_answer_payload(request, draft).is_some();
    }
    let choices = detail::answer_choices(request, "");
    !choices.is_empty() && (choices.len() == 1 || proposal_actionable || choice_selected)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfirmationKeyAction {
    Cancel,
    Confirm,
    FocusNext,
    FocusPrevious,
    Swallow,
}

fn confirmation_key_action(
    key: &str,
    is_held: bool,
    shift: bool,
    focus: ConfirmationButtonFocus,
) -> ConfirmationKeyAction {
    match key {
        "escape" => ConfirmationKeyAction::Cancel,
        "enter" | "space" if !is_held && focus == ConfirmationButtonFocus::Cancel => {
            ConfirmationKeyAction::Cancel
        }
        "enter" | "space" if !is_held && focus == ConfirmationButtonFocus::Approve => {
            ConfirmationKeyAction::Confirm
        }
        "tab" if !is_held && shift => ConfirmationKeyAction::FocusPrevious,
        "tab" if !is_held => ConfirmationKeyAction::FocusNext,
        _ => ConfirmationKeyAction::Swallow,
    }
}

fn manual_answer_payload(
    request: &hull_core::DecisionRequest,
    draft: &str,
) -> Option<(DecisionOptionId, DecisionResponsePayload)> {
    detail::answer_choices(request, draft)
        .into_iter()
        .find_map(|(option, payload, _)| {
            let is_manual = match &payload {
                DecisionResponsePayload::Reject { reason } => reason.is_some(),
                DecisionResponsePayload::ResolveBlock { answer } => !answer.trim().is_empty(),
                DecisionResponsePayload::Choose { value } => {
                    matches!(value, DecisionValue::Text(text) if text == draft)
                }
                _ => false,
            };
            is_manual.then_some((option, payload))
        })
}

fn default_accept_payload(
    option: &hull_core::DecisionOption,
    draft: &str,
) -> Option<DecisionResponsePayload> {
    match option.response {
        DecisionResponseKind::Approve => Some(DecisionResponsePayload::Approve),
        DecisionResponseKind::Reject => Some(DecisionResponsePayload::Reject {
            reason: (!draft.trim().is_empty()).then(|| draft.to_owned()),
        }),
        DecisionResponseKind::Defer => Some(DecisionResponsePayload::Defer { until: None }),
        DecisionResponseKind::ResolveBlock if !draft.trim().is_empty() => {
            Some(DecisionResponsePayload::ResolveBlock {
                answer: draft.to_owned(),
            })
        }
        DecisionResponseKind::Choose => option.constraints.iter().find_map(|constraint| {
            if let DecisionConstraint::AllowedValues(values) = constraint
                && values.len() == 1
            {
                Some(DecisionResponsePayload::Choose {
                    value: values[0].clone(),
                })
            } else {
                None
            }
        }),
        DecisionResponseKind::ResolveBlock => None,
    }
}
