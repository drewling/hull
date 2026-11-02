//! Native inbox. Presentation is disposable, every answer goes through Runtime.
mod detail;
mod keyboard;
mod loop_stop_retry;
pub(crate) mod presentation;
mod proposal;
mod proposal_actions;
mod voice;
use keyboard::{
    InboxActionAvailability, InboxChoiceKey, InboxFocusStop, InboxKeyAction, InboxKeyInputState,
    InboxKeyRoute, InboxKeyRoutingContext, inbox_choice_key, inbox_key_route,
    named_inbox_key_action, proposal_action_is_available,
};
#[cfg(test)]
use keyboard::{InboxKeyContext, inbox_key_action, voice_capture_blocks_key};

pub(crate) fn inbox_editor_tab_bindings() -> [gpui::KeyBinding; 2] {
    keyboard::editor_tab_bindings()
}
#[cfg(test)]
use presentation::option_button_label;
#[cfg(test)]
#[path = "decisions_view/tests.rs"]
mod tests;
use std::{
    collections::{HashMap, HashSet},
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
    DecisionOptionId, DecisionResponseKind, DecisionResponsePayload, DecisionValue,
    EvidenceEpisode, EvidenceTrust, ModelProposalContent, ModelProposalStatus, ProjectId, SeatId,
    Timestamp, UserModelProposal, UserModelProposalId, WakeId,
};
use hull_runtime::TransitionDecisionProposalInput;
use hull_runtime::{
    AnswerDecisionInput, DecisionInboxFilter, ManualAnswerLearningStatus,
    ProposalTerminalTransition,
};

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
const INBOX_FILTER_ORDER: [&str; 3] = ["Waiting on you", "Elsewhere", "Answered"];
#[cfg(test)]
const INBOX_FOCUS_ORDER: [&str; 4] = ["Refresh", "Waiting on you", "Elsewhere", "Answered"];

pub(crate) struct InboxCountInvalidated {
    pub snoozed_decisions: HashSet<DecisionId>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum ReviewLinkPreview {
    Text {
        label: String,
        file_name: String,
        media_type: Option<String>,
        content: String,
    },
    Binary {
        label: String,
        file_name: String,
        media_type: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfirmationButtonFocus {
    None,
    Cancel,
    Approve,
}

#[allow(clippy::struct_excessive_bools)] // Focus, detail visibility, and proposal transitions are independent UI facts.
pub(crate) struct DecisionsView {
    focus_handle: FocusHandle,
    row_focus_handle: FocusHandle,
    choice_focus_handle: FocusHandle,
    voice_focus_handle: FocusHandle,
    voice_stop_focus_handle: FocusHandle,
    snooze_undo_focus_handle: FocusHandle,
    confirmation_group_focus: FocusHandle,
    confirmation_cancel_focus: FocusHandle,
    confirmation_confirm_focus: FocusHandle,
    confirmation_focus: ConfirmationFocusState,
    choice_selection: Option<(DecisionId, usize)>,
    focus_first_row_pending: bool,
    state: InboxState,
    data: RuntimeProjectData,
    project_scope: Option<ProjectId>,
    scope_selection_reset_pending: bool,
    editor: Entity<TextareaState>,
    editor_decision: Option<DecisionId>,
    window_handle: gpui::AnyWindowHandle,
    inbox_voice: voice::InboxVoice,
    _editor_key_interceptor: Subscription,
    history: Vec<String>,
    history_for: Option<DecisionId>,
    history_task: Option<Task<()>>,
    notices: Notices,
    review_link_preview: Option<(DecisionId, ReviewLinkPreview)>,
    review_link_activation_pending: Option<DecisionId>,
    review_link_activation_request_id: u64,
    confirmation: Option<AnswerDecisionInput>,
    detail_open: bool,
    detail_visible: bool,
    snoozed_toast: Option<DecisionId>,
    direct_decision_target: Option<(Option<ProjectId>, DecisionId)>,
    direct_decision_projects: Vec<ProjectId>,
    direct_decision_request_id: u64,
    direct_decision_loading: Option<DecisionId>,
    _editor_subscription: Subscription,
    load_task: Option<Task<()>>,
    answer_task: Option<Task<()>>,
    loop_stop_retry: loop_stop_retry::LoopStopRetryState,
    proposal_evidence: HashMap<(DecisionId, UserModelProposalId), Vec<EvidenceEpisode>>,
    proposal_evidence_errors: HashMap<(DecisionId, UserModelProposalId), &'static str>,
    proposal_transition: Option<TransitionDecisionProposalInput>,
    proposal_transition_in_flight: bool,
    capture_retry_injection: CaptureRetryInjection,
    _clock: Task<()>,
}

impl gpui::EventEmitter<InboxCountInvalidated> for DecisionsView {}

impl DecisionsView {
    pub(crate) fn shell_should_defer_escape(&self) -> bool {
        self.detail_open || self.confirmation.is_some()
    }

    #[cfg(test)]
    pub(crate) fn open_detail_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.detail_open = true;
        self.focus_handle.focus(window, cx);
    }

    pub(crate) fn restore_session_snoozes(
        &mut self,
        snoozed: std::collections::HashSet<DecisionId>,
        undo_decision: Option<DecisionId>,
    ) {
        self.state.snoozed = snoozed;
        self.snoozed_toast = undo_decision.filter(|decision| self.state.snoozed.contains(decision));
        if self.snoozed_toast.is_some() {
            self.notices.confirm_action(
                "Snoozed for this session. It returns on restart.",
                Instant::now(),
            );
        }
    }

    pub(crate) fn set_project_scope(
        &mut self,
        project_scope: Option<ProjectId>,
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

        self.project_scope = project_scope;
        self.focus_first_row_pending = true;
        self.close_detail();
        self.confirmation = None;
        self.confirmation_focus = ConfirmationFocusState::Idle;
        let direct_project = self
            .state
            .selected()
            .map(|snapshot| snapshot.request.scope.project());
        let scope_excludes_direct = project_scope
            .is_some_and(|project| direct_project != Some(project))
            && self.state.direct_detail_id().is_some();
        self.scope_selection_reset_pending = scope_excludes_direct && self.state.answer_in_flight;
        if scope_excludes_direct && !self.state.answer_in_flight {
            self.clear_direct_detail_for_scope_change(cx);
        }
        self.reload(false, cx);
    }

    pub(crate) fn snooze_from_project_home(
        &mut self,
        decision: DecisionId,
        cx: &mut Context<Self>,
    ) {
        if self.state.snoozed.insert(decision) {
            self.snoozed_toast = Some(decision);
            self.notices.confirm_action(
                "Snoozed for this session. It returns on restart.",
                Instant::now(),
            );
            cx.emit(InboxCountInvalidated {
                snoozed_decisions: self.state.snoozed.clone(),
            });
            cx.notify();
        }
    }

    pub(crate) fn new(
        data: RuntimeProjectData,
        initial_filter: DecisionInboxFilter,
        capture_retry_proposal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_scoped(
            data,
            initial_filter,
            None,
            capture_retry_proposal,
            window,
            cx,
        )
    }

    pub(crate) fn new_scoped(
        data: RuntimeProjectData,
        initial_filter: DecisionInboxFilter,
        project_scope: Option<ProjectId>,
        capture_retry_proposal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let window_handle = window.window_handle();
        let row_focus_handle = cx.focus_handle().tab_stop(true);
        let choice_focus_handle = cx.focus_handle().tab_stop(true);
        let voice_focus_handle = cx.focus_handle();
        let voice_stop_focus_handle = cx.focus_handle();
        let snooze_undo_focus_handle = cx.focus_handle();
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
            let is_editor_command =
                named_inbox_key_action(&event, cx.try_global::<crate::keymap::KeymapState>())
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
                this.invalidate_answer_voice(cx);
                cx.notify();
            }
        });
        let clock = Self::start_clock(cx);
        let mut view = Self {
            focus_handle,
            row_focus_handle,
            choice_focus_handle,
            voice_focus_handle,
            voice_stop_focus_handle,
            snooze_undo_focus_handle,
            confirmation_group_focus,
            confirmation_cancel_focus,
            confirmation_confirm_focus,
            confirmation_focus: ConfirmationFocusState::Idle,
            choice_selection: None,
            focus_first_row_pending: false,
            state: InboxState::default(),
            data,
            project_scope,
            scope_selection_reset_pending: false,
            editor,
            editor_decision: None,
            window_handle,
            inbox_voice: voice::InboxVoice::default(),
            _editor_key_interceptor: editor_key_interceptor,
            history: Vec::new(),
            history_for: None,
            history_task: None,
            notices: Notices::default(),
            review_link_preview: None,
            review_link_activation_pending: None,
            review_link_activation_request_id: 0,
            confirmation: None,
            detail_open: false,
            detail_visible: false,
            snoozed_toast: None,
            direct_decision_target: None,
            direct_decision_projects: Vec::new(),
            direct_decision_request_id: 0,
            direct_decision_loading: None,
            _editor_subscription: subscription,
            load_task: None,
            answer_task: None,
            loop_stop_retry: loop_stop_retry::LoopStopRetryState::default(),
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
        })
    }

    pub(crate) fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_first_row_pending = true;
        if window.bounds().size.width < px(INBOX_DETAIL_BREAKPOINT) {
            self.close_detail();
        }
        if self.state.selected().is_none() {
            if let Some(id) = first_visible_decision_id(&self.state) {
                if self.state.select(Some(id)) {
                    self.invalidate_review_link_activation();
                }
            } else {
                self.focus_handle.focus(window, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn refresh_external(
        &mut self,
        changed_decisions: &[hull_core::DecisionId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        changed_projects: &[ProjectId],
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<bool> {
        if let Some(snapshot) = self
            .state
            .selected()
            .filter(|snapshot| changed_projects.contains(&snapshot.request.scope.project()))
            .cloned()
        {
            self.reconcile_decision(&snapshot, cx);
        }
        self.confirmation = None;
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
                model_proposal: None,
                note: None,
            },
            fence: None,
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

    fn reload(&mut self, append: bool, cx: &mut Context<Self>) {
        self.reload_with_completion(append, None, cx);
    }

    fn reload_with_completion(
        &mut self,
        append: bool,
        completion: Option<oneshot::Sender<bool>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(snapshot) = self.state.selected().cloned()
            && self.state.needs_reconciliation(snapshot.request.id)
        {
            self.reconcile_decision(&snapshot, cx);
        }
        self.confirmation = None;
        let cursor = if append {
            self.state.next.clone()
        } else {
            None
        };
        let request = self.state.begin_load(self.state.filter);
        let filter = self.state.filter;
        let project_scope = self.project_scope;
        let data = self.data.clone();
        let existing_projects = self.state.authorized_projects.clone();
        let snoozed = self.state.snoozed.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let mut completion = completion;
            let projects = if append {
                Ok((existing_projects, HashMap::new()))
            } else {
                load_workspace_projects(&data).await
            };
            let (ids, project_names) = match projects {
                Ok((ids, names)) => (ids, names),
                Err(error) => {
                    Self::finish_failed_load(&this, cx, request, &error, append, &mut completion);
                    return;
                }
            };
            let query_ids = inbox_query_project_ids(&ids, project_scope);
            let result = data
                .load_inbox(request, query_ids.clone(), filter, cursor)
                .await;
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
                Some(data.load_inbox_count_excluding(query_ids, snoozed).await)
            };
            let load_succeeded = result.result.is_ok()
                && count.as_ref().is_none_or(|outcome| outcome.result.is_ok());
            let applied = this.update(cx, |this, cx| {
                let disconnected = matches!(&result.result, Err(ProjectLoadError::ExecutorStopped));
                let selected_before_load = this.state.selected;
                let accepted = this.state.finish_load(
                    result.request,
                    result.result.map_err(|e| read_error(&e).to_owned()),
                    append,
                );
                if !accepted {
                    return false;
                }
                if this.state.selected != selected_before_load {
                    this.invalidate_review_link_activation();
                }
                this.state.apply_load_metadata(
                    result.request,
                    (!append).then_some(project_names),
                    (!append).then_some(ids),
                    seat_names,
                    count.map(|count| {
                        count.result.map_or(
                            crate::decisions::InboxCountState::Failed,
                            crate::decisions::InboxCountState::Ready,
                        )
                    }),
                    append,
                );
                this.refresh_proposal_evidence(cx);
                this.notices.disconnected = disconnected;
                if disconnected {
                    this.state.status = InboxStatus::Disconnected;
                }
                this.refresh_history(cx);
                cx.notify();
                load_succeeded
            });
            if let Some(completion) = completion.take() {
                let _ = completion.send(applied.unwrap_or(false));
            }
        }));
        cx.notify();
    }

    fn finish_failed_load(
        this: &gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncApp,
        request: CommandId,
        error: &ProjectLoadError,
        append: bool,
        completion: &mut Option<oneshot::Sender<bool>>,
    ) {
        let _ = this.update(cx, |this, cx| {
            let accepted =
                this.state
                    .finish_load(request, Err(read_error(error).to_owned()), append);
            if !accepted {
                return;
            }
            this.state.inbox_count = crate::decisions::InboxCountState::Failed;
            cx.notify();
        });
        if let Some(completion) = completion.take() {
            let _ = completion.send(false);
        }
    }

    fn reconcile_decision(
        &mut self,
        snapshot: &hull_core::DecisionSnapshot,
        cx: &mut Context<Self>,
    ) {
        let decision = snapshot.request.id;
        let project = snapshot.request.scope.project();
        let projects = self.state.authorized_projects.clone();
        let data = self.data.clone();
        let Some(request) = self.state.begin_reconciliation(decision) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = data
                .load_decision_snapshot(projects, project, decision)
                .await
                .map_err(|error| read_error(&error).to_owned());
            let _ = this.update(cx, |this, cx| {
                if this.state.finish_reconciliation(decision, request, result) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn snooze_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.state.snooze_selected() {
            self.snoozed_toast = Some(id);
            self.confirmation = None;
            self.notices.confirm_action(
                "Snoozed for this session. It returns on restart.",
                Instant::now(),
            );
            cx.emit(InboxCountInvalidated {
                snoozed_decisions: self.state.snoozed.clone(),
            });
            if self.state.selected().is_some() {
                self.row_focus_handle.focus(window, cx);
            } else {
                self.snooze_undo_focus_handle.focus(window, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn undo_snooze(
        &mut self,
        id: DecisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.undo_snooze(id) {
            self.snoozed_toast = None;
            self.notices.toast = None;
            self.select(id, window, cx);
            cx.emit(InboxCountInvalidated {
                snoozed_decisions: self.state.snoozed.clone(),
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

    fn inbox_key_route_at_focus(
        &self,
        named_action: Option<InboxKeyAction>,
        focus: InboxFocusStop,
        event: &gpui::KeyDownEvent,
        key: &str,
    ) -> InboxKeyRoute {
        let input_state = if event.is_held {
            InboxKeyInputState::Held
        } else if event.keystroke.modifiers.platform
            || event.keystroke.modifiers.control
            || event.keystroke.modifiers.alt
            || event.keystroke.modifiers.shift
        {
            InboxKeyInputState::Modified
        } else {
            InboxKeyInputState::Plain
        };
        let answer_action = if self.state.can_answer() {
            InboxActionAvailability::Available
        } else {
            InboxActionAvailability::Unavailable
        };
        let proposal_action = if self.current_proposal_is_actionable() {
            InboxActionAvailability::Available
        } else {
            InboxActionAvailability::Unavailable
        };
        let retry_action = if self.can_retry_selected() {
            InboxActionAvailability::Available
        } else {
            InboxActionAvailability::Unavailable
        };
        let choice_key = if self.detail_open {
            let has_answer_choices = self.state.selected().is_some_and(|snapshot| {
                !detail::answer_choices(&snapshot.request, &self.state.draft).is_empty()
            });
            inbox_choice_key(focus, key, has_answer_choices)
        } else {
            InboxChoiceKey::None
        };
        inbox_key_route(InboxKeyRoutingContext {
            named_action,
            focus,
            input_state,
            detail_open: self.detail_open,
            answer_action,
            proposal_action,
            retry_action,
            choice_key,
        })
    }

    fn dispatch_inbox_action(
        &mut self,
        action: InboxKeyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match action {
            InboxKeyAction::Dictate => {
                if !self.inbox_voice_can_toggle(window) {
                    window.prevent_default();
                    return true;
                }
                let control_state = match self.inbox_voice.state {
                    voice::VoiceState::Idle | voice::VoiceState::Draft => {
                        crate::voice_controls::VoiceControlState::Ready
                    }
                    voice::VoiceState::Starting => {
                        crate::voice_controls::VoiceControlState::Starting
                    }
                    voice::VoiceState::CancellingStart => {
                        crate::voice_controls::VoiceControlState::Cancelling
                    }
                    voice::VoiceState::Recording { .. } => {
                        crate::voice_controls::VoiceControlState::Recording
                    }
                    voice::VoiceState::Transcribing { .. } => {
                        crate::voice_controls::VoiceControlState::Transcribing
                    }
                    voice::VoiceState::Failed => crate::voice_controls::VoiceControlState::Failed,
                };
                match crate::voice_controls::voice_toggle_action(control_state) {
                    crate::voice_controls::VoiceToggleAction::Start => self.record_answer(cx),
                    crate::voice_controls::VoiceToggleAction::Cancel => {
                        self.cancel_answer_recording(cx);
                    }
                    crate::voice_controls::VoiceToggleAction::Stop => {
                        self.stop_answer_recording(cx);
                    }
                    crate::voice_controls::VoiceToggleAction::Ignore => {}
                }
                window.prevent_default();
                true
            }
            InboxKeyAction::CloseDetail => {
                self.close_detail();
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
                self.snooze_selected(window, cx);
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

    fn select(&mut self, id: DecisionId, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.select(Some(id)) {
            self.invalidate_review_link_activation();
            self.direct_decision_request_id = self.direct_decision_request_id.wrapping_add(1);
            self.direct_decision_target = None;
            self.direct_decision_projects.clear();
            self.direct_decision_loading = None;
            self.cancel_answer_recording(cx);
            self.inbox_voice = voice::InboxVoice::default();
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

    pub(crate) fn open_decision(
        &mut self,
        project: Option<ProjectId>,
        id: DecisionId,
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
            self.inbox_voice = voice::InboxVoice::default();
            self.state.select(Some(id));
            self.detail_open = true;
            self.editor_decision = None;
            self.confirmation = None;
            self.refresh_history(cx);
            self.refresh_proposal_evidence(cx);
        } else if self.state.begin_direct_detail(id) {
            self.direct_decision_target = Some((project, id));
            self.direct_decision_projects.clear();
            self.cancel_answer_recording(cx);
            self.inbox_voice = voice::InboxVoice::default();
            self.detail_open = true;
            self.editor_decision = None;
            self.confirmation = None;
            self.history.clear();
            self.history_for = None;
            self.notices.error = None;
            self.load_direct_decision(project, id, cx);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn seed_review_link_activation_for_test(&mut self, decision: DecisionId) -> u64 {
        self.detail_visible = true;
        self.state.selected = Some(decision);
        self.review_link_activation_request_id =
            self.review_link_activation_request_id.wrapping_add(1);
        self.review_link_activation_pending = Some(decision);
        self.review_link_activation_request_id
    }

    pub(crate) fn invalidate_review_link_activation(&mut self) {
        self.review_link_activation_request_id =
            self.review_link_activation_request_id.wrapping_add(1);
        self.review_link_preview = None;
        self.review_link_activation_pending = None;
    }

    fn close_detail(&mut self) {
        self.detail_open = false;
        self.invalidate_review_link_activation();
    }

    fn review_link_activation_is_current(&self, request_id: u64, decision: DecisionId) -> bool {
        self.review_link_activation_request_id == request_id
            && self.detail_visible
            && self.state.selected == Some(decision)
    }

    fn load_direct_decision(
        &mut self,
        project: Option<ProjectId>,
        decision: DecisionId,
        cx: &mut Context<Self>,
    ) {
        if !self.state.begin_direct_detail_refresh(decision) {
            return;
        }
        self.direct_decision_request_id = self.direct_decision_request_id.wrapping_add(1);
        let request_id = self.direct_decision_request_id;
        self.direct_decision_target = Some((project, decision));
        self.direct_decision_loading = Some(decision);
        self.notices.error = None;
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let result = match load_workspace_projects(&data).await {
                Ok((projects, _)) => {
                    let candidates = project.map_or_else(|| projects.clone(), |id| vec![id]);
                    let mut snapshot = None;
                    let mut error = None;
                    for candidate in candidates {
                        match data
                            .load_decision_snapshot(projects.clone(), candidate, decision)
                            .await
                        {
                            Ok(Some(found)) => {
                                snapshot = Some(found);
                                break;
                            }
                            Ok(None) => {}
                            Err(load_error) => {
                                error = Some(load_error);
                                break;
                            }
                        }
                    }
                    match error {
                        Some(error) => Err(error),
                        None => Ok((projects, snapshot)),
                    }
                }
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| {
                if this.direct_decision_request_id != request_id
                    || this.direct_decision_target != Some((project, decision))
                    || this.state.selected != Some(decision)
                {
                    return;
                }
                this.direct_decision_loading = None;
                match result {
                    Ok((projects, Some(snapshot))) => {
                        this.direct_decision_projects.clone_from(&projects);
                        if this.state.finish_direct_detail(decision, Some(snapshot)) {
                            this.notices.error = None;
                            this.refresh_history_with_projects(projects, cx);
                            this.refresh_proposal_evidence(cx);
                        }
                    }
                    Ok((projects, None)) => {
                        this.direct_decision_projects = projects;
                        this.state.finish_direct_detail(decision, None);
                        this.notices.error =
                            Some("This decision is no longer available.".to_owned());
                    }
                    Err(error) => {
                        this.state.finish_direct_detail(decision, None);
                        this.notices.error = Some(read_error(&error).to_owned());
                        if matches!(error, ProjectLoadError::ExecutorStopped) {
                            this.notices.disconnected = true;
                            this.state.status = InboxStatus::Disconnected;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_history(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.state.selected() else {
            self.history.clear();
            return;
        };
        let id = selected.request.id;
        let projects = if self.state.direct_detail_id() == Some(id) {
            self.direct_decision_projects.clone()
        } else {
            self.state.authorized_projects.clone()
        };
        self.refresh_history_with_projects(projects, cx);
    }

    fn refresh_history_with_projects(&mut self, projects: Vec<ProjectId>, cx: &mut Context<Self>) {
        self.refresh_loop_stop_retry(cx);
        self.history.clear();
        let Some(selected) = self.state.selected() else {
            return;
        };
        let id = selected.request.id;
        self.history_for = Some(id);
        let project = selected.request.scope.project();
        let has_terminal_proposal = selected.model_proposal.as_ref().is_some_and(|proposal| {
            matches!(
                &proposal.status,
                ModelProposalStatus::Accepted { .. } | ModelProposalStatus::Rejected { .. }
            )
        });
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
                    Ok(submission) => {
                        this.state.finish_answer(command, Ok(()));
                        this.clear_pending_scope_selection_reset(cx);
                        let confirmation = match submission.learning {
                            ManualAnswerLearningStatus::Unavailable => {
                                "Answer recorded; learning could not be updated."
                            }
                            ManualAnswerLearningStatus::NotApplicable
                            | ManualAnswerLearningStatus::Disabled
                            | ManualAnswerLearningStatus::Drained => "Answer recorded",
                        };
                        this.notices.confirm_action(confirmation, Instant::now());
                        cx.emit(InboxCountInvalidated {
                            snoozed_decisions: this.state.snoozed.clone(),
                        });
                        this.reload_after_answer(cx);
                    }
                    Err(AnswerSubmissionError::Rejected(reason)) => {
                        let finished = this.state.finish_rejected_answer(command, reason);
                        this.clear_pending_scope_selection_reset(cx);
                        if finished {
                            this.reload_after_answer(cx);
                        }
                    }
                    Err(AnswerSubmissionError::RetrySameCommand(error)) => {
                        this.state.finish_answer_with_status(
                            command,
                            retry_answer_status(&error).to_owned(),
                        );
                        let scope_selection_reset = this.clear_pending_scope_selection_reset(cx);
                        if matches!(error, ProjectLoadError::ExecutorStopped) {
                            this.notices.disconnected = true;
                            this.state.status = InboxStatus::Disconnected;
                        } else if scope_selection_reset {
                            this.reload(false, cx);
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = self.state.retry_answer() {
            self.submit(input, cx);
        } else if let Some((project, decision)) =
            self.direct_decision_target.filter(|(_, decision)| {
                self.state.selected == Some(*decision)
                    && self.state.direct_detail_id() == Some(*decision)
            })
        {
            self.load_direct_decision(project, decision, cx);
        } else if self.proposal_transition.is_some() {
            self.submit_proposal_transition(cx);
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

    fn reload_after_answer(&mut self, cx: &mut Context<Self>) {
        self.reload(false, cx);
        if let Some((project, decision)) = self.direct_decision_target.filter(|(_, decision)| {
            self.state.selected == Some(*decision)
                && self.state.direct_detail_id() == Some(*decision)
        }) {
            self.load_direct_decision(project, decision, cx);
        }
    }
}

impl DecisionsView {
    fn clear_direct_detail_for_scope_change(&mut self, cx: &mut Context<Self>) {
        if self.state.direct_detail_id().is_none() || !self.state.select(None) {
            return;
        }
        self.direct_decision_request_id = self.direct_decision_request_id.wrapping_add(1);
        self.direct_decision_target = None;
        self.direct_decision_projects.clear();
        self.direct_decision_loading = None;
        self.cancel_answer_recording(cx);
        self.inbox_voice = voice::InboxVoice::default();
        self.editor_decision = None;
        self.confirmation = None;
        self.confirmation_focus = ConfirmationFocusState::Idle;
        self.history.clear();
        self.history_for = None;
        self.notices.error = None;
        self.invalidate_review_link_activation();
    }

    fn clear_pending_scope_selection_reset(&mut self, cx: &mut Context<Self>) -> bool {
        if self.scope_selection_reset_pending && !self.state.answer_in_flight {
            self.scope_selection_reset_pending = false;
            self.clear_direct_detail_for_scope_change(cx);
            true
        } else {
            false
        }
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
        self.confirmation_focus = ConfirmationFocusState::Active;
        self.confirmation_cancel_focus.focus(window, cx);
    }
}

fn retry_answer_status(error: &ProjectLoadError) -> &'static str {
    match error {
        ProjectLoadError::Busy => "Runtime is busy. Your draft is kept.",
        ProjectLoadError::ExecutorStopped => {
            "Runtime disconnected. Reconnect before answering. Your draft is kept."
        }
        ProjectLoadError::Runtime(_) | ProjectLoadError::TaskFailed(_) => {
            "Couldn't confirm the result. Your draft is kept. Repeating this attempt won't answer twice."
        }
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
