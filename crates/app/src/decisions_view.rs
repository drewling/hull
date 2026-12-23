//! Native inbox. Presentation is disposable, every answer goes through Runtime.
mod answer;
#[cfg(test)]
use answer::manual_answer_payload;
use answer::{default_accept_payload, footer_can_answer, option_payloads};
mod correction;
mod detail;
mod detail_recovery;
mod key_dispatch;
mod keyboard;
mod loading;
mod workspace_count;
pub(crate) use workspace_count::WorkspaceInboxCount;
pub(crate) mod presentation;
mod triage;
use crate::dictation::Dictation;
#[cfg(test)]
use keyboard::voice_capture_blocks_key;
use keyboard::{
    InboxActionAvailability, InboxChoiceKey, InboxFocusStop, InboxKeyAction, InboxKeyInputState,
    InboxKeyRoute, InboxKeyRoutingContext, inbox_choice_key, inbox_key_route,
    named_inbox_key_action,
};

#[cfg(test)]
pub(crate) mod tests;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Instant,
};
use tokio::sync::oneshot;

use gpui::{
    Context, Entity, FocusHandle, Focusable, Render, Subscription, Task, Window, actions, div,
    prelude::*, px,
};
use gpui_component::{
    Disableable,
    input::{InputEvent, Textarea, TextareaState},
};
use gpui_kit::TestSupportExt as _;
use hull_core::{
    Actor, AnswerOrigin, CommandId, DecisionAnswer, DecisionConstraint, DecisionId,
    DecisionOptionId, DecisionResponseKind, DecisionResponsePayload, DecisionValue, ProjectId,
    SeatId, WakeId,
};
#[cfg(test)]
use {crate::runtime_data::RuntimeProjectData, hull_runtime::DecisionInboxFilter};

use crate::{
    decisions::{InboxState, InboxStatus, InboxTab},
    hull_row::HullRow,
    notices::Notices,
    runtime_data::{AnswerSubmissionError, ProjectLoadError, ProjectSelection, RuntimeHostData},
    seat_view::file_preview::FilePreview,
    theme::{
        BODY_SIZE, CONTROL_HEIGHT_SM, LIST_ROW_HEIGHT, META_SIZE, PAGE_TITLE_LINE, TITLE_SIZE,
        spacing,
    },
};

actions!(
    hull_inbox,
    [
        ShowInbox,
        CloseInboxDetail,
        MoveNextInboxItem,
        MovePreviousInboxItem,
        ActivateInboxItem,
        FocusInboxChoices,
        FocusNextInboxControl,
        FocusPreviousInboxControl,
    ]
);

pub(crate) fn tab_bindings() -> [gpui::KeyBinding; 4] {
    [
        gpui::KeyBinding::new("tab", FocusNextInboxControl, Some("Inbox")),
        gpui::KeyBinding::new("shift-tab", FocusPreviousInboxControl, Some("Inbox")),
        gpui::KeyBinding::new("tab", FocusNextInboxControl, Some("Inbox > Input")),
        gpui::KeyBinding::new(
            "shift-tab",
            FocusPreviousInboxControl,
            Some("Inbox > Input"),
        ),
    ]
}
const INBOX_FILTER_ORDER: [&str; 2] = ["Needs you", "Answered"];
const INBOX_DETAIL_BREAKPOINT: f32 = 1100.0;
const INBOX_LIST_WIDTH: f32 = 352.0;
const INBOX_LIST_MIN_WIDTH: f32 = 280.0;
/// The narrowest the question beside an open file may be before the file replaces it.
const INBOX_DETAIL_MIN_WIDTH: f32 = 360.0;
const INBOX_SKELETON_ROW_HEIGHT: f32 = 45.0;
const INBOX_SKELETON_LINE_HEIGHT: f32 = 10.0;
const INBOX_ANSWER_INPUT_HEIGHT: f32 = 58.0;

fn join_question_punctuation(question: String) -> String {
    let mut joined = String::with_capacity(question.len());
    let mut previous = None;
    let mut characters = question.chars().peekable();
    while let Some(character) = characters.next() {
        if (character == '?'
            || (characters.peek().is_none() && matches!(character, '!' | '.' | ':' | ';')))
            && previous
                .is_some_and(|previous: char| !previous.is_whitespace() && previous != '\u{2060}')
        {
            joined.push('\u{2060}');
        }
        joined.push(character);
        previous = Some(character);
    }
    joined
}

fn retry_toast(
    window: &mut Window,
    cx: &mut gpui::App,
    view: gpui::WeakEntity<DecisionsView>,
    message: &'static str,
    retry: impl Fn(&mut DecisionsView, &mut Window, &mut Context<DecisionsView>) + 'static,
) {
    use crate::toast_stack::ToastWindowExt as _;
    let retry = Rc::new(retry);
    window.push_toast(
        crate::toast_stack::Notice::error()
            .id1::<DecisionsView>(message)
            .content(move || {
                div()
                    .id("inbox-toast-message")
                    .role(gpui::Role::Status)
                    .aria_label(message)
                    .child(message)
                    .test_support()
                    .into_any_element()
            })
            .action(move |_, cx| {
                let retry = retry.clone();
                let view = view.clone();
                let notification = cx.weak_entity();
                crate::components::toast_retry("retry-inbox-toast").on_click(
                    move |_, window, cx| {
                        notification
                            .update(cx, |notice, cx| notice.dismiss(window, cx))
                            .ok();
                        view.update(cx, |view, cx| retry(view, window, cx)).ok();
                    },
                )
            }),
        cx,
    );
}

pub(crate) struct InboxCountInvalidated;

pub(crate) struct OpenRequestingSeat {
    pub project: Option<ProjectId>,
    pub seat: SeatId,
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
    /// Why each loaded question's continuation stopped, when it did.
    continuation_stops:
        HashMap<DecisionId, (hull_core::WakeStopReason, Option<hull_core::WakeFailure>)>,
    submitted_decisions: HashMap<DecisionId, Option<ProjectId>>,
    pending_continuation_reads: HashMap<DecisionId, Option<ProjectId>>,
    continuation_read_task: Option<Task<()>>,
    triage_retry_task: Option<Task<()>>,
    triage_retry_error: Option<(DecisionId, hull_core::DecisionRevision)>,
    triage_toast_invalidating: bool,
    focus_handle: FocusHandle,
    escape_key_down: bool,
    _escape_focus_out: Subscription,
    _escape_focus_lost: Subscription,
    segment_group_focus: FocusHandle,
    detail_focus_handle: FocusHandle,
    row_focus_handle: FocusHandle,
    list_scroll: gpui::ScrollHandle,
    detail_scroll: gpui::ScrollHandle,
    answer_was_focused: Rc<Cell<bool>>,
    requester_focus: FocusHandle,
    requester_was_focused: Rc<Cell<bool>>,
    reveal_selected_row: Rc<Cell<bool>>,
    choice_focus_handle: FocusHandle,
    voice_focus_handle: FocusHandle,
    choice_selection: Option<(DecisionId, usize)>,
    choice_focus: Option<(DecisionId, usize)>,
    focus_first_row_pending: bool,
    initial_focus_request: Option<tokio_util::sync::CancellationToken>,
    row_focus_request: Option<tokio_util::sync::CancellationToken>,
    state: InboxState,
    data: RuntimeHostData,
    project_scope: Option<ProjectId>,
    pub(crate) mission_scope: Option<hull_core::Scope>,
    workspace_count: Option<Entity<WorkspaceInboxCount>>,
    scope_reload_after_answer_pending: bool,
    editor: Entity<TextareaState>,
    editor_decision: Option<DecisionId>,
    /// A project file the selected question links to, open beside it.
    file_preview: Entity<FilePreview>,
    _file_preview_observer: Subscription,
    dictation: Entity<Dictation>,
    _editor_key_interceptor: Subscription,
    history: Vec<String>,
    recorded_answer: Option<(DecisionId, DecisionAnswer)>,
    answered_at: Option<(DecisionId, hull_core::Timestamp)>,
    correction: Option<correction::CorrectionState>,
    correction_drafts: HashMap<DecisionId, String>,
    history_for: Option<DecisionId>,
    history_task: Option<Task<()>>,
    notices: Notices,
    detail_open: bool,
    detail_visible: bool,
    detail_active: bool,
    /// Something changed while the Inbox was hidden, so its rows are read again when it shows.
    reload_pending: bool,
    detail_read_error: Option<Rc<str>>,
    detail_read_dismissed: bool,
    direct_decision_target: Option<(Option<ProjectId>, DecisionId)>,
    direct_decision_projects: Vec<ProjectId>,
    direct_decision_task: Option<Task<()>>,
    direct_decision_loading: Option<DecisionId>,
    _editor_subscription: Subscription,
    _window_bounds: Option<Subscription>,
    window_handle: gpui::AnyWindowHandle,
    load_task: Option<Task<()>>,
    failed_load: Option<(CommandId, bool)>,
    answer_task: Option<Task<()>>,
    /// Repaints once when a load has run long enough to show the skeleton.
    _skeleton_deadline: Option<Task<()>>,
}

impl gpui::EventEmitter<InboxCountInvalidated> for DecisionsView {}
impl gpui::EventEmitter<OpenRequestingSeat> for DecisionsView {}

impl DecisionsView {
    pub(crate) fn set_project_scope(
        &mut self,
        scope: Option<hull_core::Scope>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_scope = scope.map(|scope| scope.project());
        let mission_scope = scope.filter(|scope| scope.mission().is_some());
        let filter_changed = project_scope.is_some() && self.state.filter != InboxTab::NeedsYou;
        if project_scope.is_some() {
            self.state.change_filter(InboxTab::NeedsYou);
        }
        if self.project_scope == project_scope
            && self.mission_scope == mission_scope
            && !filter_changed
        {
            return;
        }

        self.cancel_pending_focus();
        self.scope_reload_after_answer_pending |= self.state.answer_in_flight;
        self.clear_correction(cx);
        self.recorded_answer = None;
        self.project_scope = project_scope;
        self.mission_scope = mission_scope;
        self.focus_first_row_pending = true;
        self.close_detail(window, cx);
        self.state.clear_for_project_scope_change();
        self.direct_decision_task = None;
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
        self.clear_detail_read_error(cx);
        self.reload(false, cx);
    }

    #[cfg(test)]
    pub(crate) fn new(
        data: &RuntimeProjectData,
        initial_filter: DecisionInboxFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_host(data.host_data(), initial_filter, None, window, cx)
    }

    #[cfg(test)]
    pub(crate) fn new_host(
        data: RuntimeHostData,
        initial_filter: DecisionInboxFilter,
        project_scope: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::build(
            data,
            InboxTab::from_filter(initial_filter),
            project_scope,
            window,
            cx,
        );
        view.start(window, cx);
        view
    }

    pub(crate) fn new_workspace(
        data: RuntimeHostData,
        project_scope: Option<ProjectId>,
        count: Entity<WorkspaceInboxCount>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::build(data, InboxTab::NeedsYou, project_scope, window, cx);
        cx.observe(&count, |view, _, cx| {
            if view.project_scope.is_none() {
                cx.notify();
            }
        })
        .detach();
        view.workspace_count = Some(count);
        view.start(window, cx);
        view
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload(false, cx);
        let previous_focus = window.focused(cx);
        let request = tokio_util::sync::CancellationToken::new();
        self.initial_focus_request = Some(request.clone());
        cx.on_next_frame(window, move |view, window, cx| {
            if request.is_cancelled() {
                return;
            }
            view.initial_focus_request = None;
            let focused = window.focused(cx);
            if focused.is_none() || focused == previous_focus {
                view.focus(window, cx);
            }
        });
    }

    pub(crate) fn inbox_count(&self, cx: &gpui::App) -> crate::decisions::InboxCountState {
        if self.project_scope.is_none()
            && let Some(count) = &self.workspace_count
        {
            return count.read(cx).state;
        }
        self.state.inbox_count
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
        let mut view = Self::build(data, InboxTab::NeedsYou, project, window, cx);
        view.inline = true;
        view.inline_source = Some((seat, run, message, call));
        view.state.status = InboxStatus::Ready;
        view.open_decision(project, decision, window, cx);
        view
    }

    fn build(
        data: RuntimeHostData,
        initial_filter: InboxTab,
        project_scope: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("Your answer…"));
        let editor_focus = editor.read(cx).focus_handle(cx);
        let file_preview = cx.new(|cx| {
            FilePreview::new(
                data.clone(),
                None,
                None,
                editor_focus.clone(),
                INBOX_DETAIL_MIN_WIDTH,
                cx,
            )
        });
        let file_preview_observer = cx.observe(&file_preview, |_, _, cx| cx.notify());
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
        let focus_handle = cx.focus_handle();
        let escape_focus_out = cx.on_focus_out(&focus_handle, window, |this, _, _, _| {
            this.escape_key_down = false;
        });
        let escape_focus_lost = cx.on_focus_lost(window, |this, _, _| {
            this.escape_key_down = false;
        });
        let mut view = Self {
            inline: false,
            inline_source: None,
            inline_refresh_pending: false,
            continuation_stops: HashMap::new(),
            submitted_decisions: HashMap::new(),
            pending_continuation_reads: HashMap::new(),
            continuation_read_task: None,
            triage_retry_task: None,
            triage_retry_error: None,
            triage_toast_invalidating: false,
            focus_handle,
            escape_key_down: false,
            _escape_focus_out: escape_focus_out,
            _escape_focus_lost: escape_focus_lost,
            segment_group_focus: cx.focus_handle(),
            detail_focus_handle: cx.focus_handle(),
            row_focus_handle: cx.focus_handle().tab_stop(true),
            choice_focus_handle: cx.focus_handle().tab_stop(true),
            voice_focus_handle: cx.focus_handle(),
            choice_selection: None,
            choice_focus: None,
            focus_first_row_pending: false,
            initial_focus_request: None,
            row_focus_request: None,
            list_scroll: gpui::ScrollHandle::new(),
            detail_scroll: gpui::ScrollHandle::new(),
            answer_was_focused: Rc::new(Cell::new(false)),
            requester_focus: cx.focus_handle(),
            requester_was_focused: Rc::new(Cell::new(false)),
            reveal_selected_row: Rc::new(Cell::new(false)),
            state: InboxState::default(),
            dictation: cx.new(|cx| Dictation::new(editor.clone(), &data, window, cx)),
            data,
            project_scope,
            mission_scope: None,
            workspace_count: None,
            scope_reload_after_answer_pending: false,
            editor,
            editor_decision: None,
            file_preview,
            _file_preview_observer: file_preview_observer,
            _editor_key_interceptor: editor_key_interceptor,
            history: Vec::new(),
            recorded_answer: None,
            answered_at: None,
            correction: None,
            correction_drafts: HashMap::new(),
            history_for: None,
            history_task: None,
            notices: Notices::default(),
            detail_open: false,
            detail_visible: window.bounds().size.width >= px(INBOX_DETAIL_BREAKPOINT),
            detail_active: true,
            reload_pending: false,
            detail_read_error: None,
            detail_read_dismissed: false,
            direct_decision_target: None,
            direct_decision_projects: Vec::new(),
            direct_decision_task: None,
            direct_decision_loading: None,
            _editor_subscription: subscription,
            _window_bounds: None,
            window_handle: window.window_handle(),
            load_task: None,
            failed_load: None,
            answer_task: None,
            _skeleton_deadline: None,
        };
        view._window_bounds = Some(cx.observe_window_bounds(window, |view, window, cx| {
            view.sync_detail_visibility(window, cx)
        }));
        if let Some(prefs) = cx.try_global::<crate::voice_preferences::VoicePreferences>() {
            view.state.set_aside = prefs.set_aside.clone();
        }
        view.state.filter = initial_filter;
        view
    }

    pub(crate) fn cancel_pending_focus(&mut self) {
        if let Some(request) = self.initial_focus_request.take() {
            request.cancel();
        }
        if let Some(request) = self.row_focus_request.take() {
            request.cancel();
        }
        self.focus_first_row_pending = false;
    }

    pub(crate) fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_pending_focus();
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for decision in changed_decisions {
            if let Some(project) = self.submitted_decisions.get(decision).copied() {
                self.refresh_answer_continuation(project, *decision, cx);
            }
        }
        if let Some((project, decision)) = self.direct_decision_target
            && changed_decisions.contains(&decision)
        {
            self.load_direct_decision(project, decision, cx);
        }
        if self.detail_active {
            self.reload(false, cx);
        } else {
            self.reload_pending = true;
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
        if let Some((project, decision)) = self.direct_decision_target
            && changed_projects
                .is_none_or(|projects| project.is_none_or(|id| projects.contains(&id)))
        {
            self.load_direct_decision(project, decision, cx);
        }
        let (completion, receiver) = oneshot::channel();
        if self.detail_active {
            self.reload_with_completion(false, Some(completion), cx);
        } else {
            self.reload_pending = true;
        }
        receiver
    }

    fn accept_selected(&mut self, cx: &mut Context<Self>) {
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
        self.choose(option.id, payload, cx);
    }

    fn select(
        &mut self,
        id: DecisionId,
        open_detail: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.select(Some(id)) {
            self.direct_decision_task = None;
            self.direct_decision_target = None;
            self.direct_decision_projects.clear();
            self.direct_decision_loading = None;
            self.sync_answer_editor(window, cx);
            if self.state.pending_answer.is_none() {
                self.choice_selection = None;
            }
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
        self.close_file_preview(window, cx);
        self.editor_decision = self.state.selected;
        let draft = self.state.draft.clone();
        self.editor
            .update(cx, |editor, cx| editor.set_value(draft, window, cx));
    }

    fn can_retry_selected(&self) -> bool {
        self.state.can_retry_answer()
            || self.state.error.is_some()
            || self.notices.error.is_some()
            || self.detail_read_error.is_some()
    }

    pub(crate) fn open_decision(
        &mut self,
        project: Option<ProjectId>,
        id: DecisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_pending_focus();
        if self.state.rows.iter().any(|row| row.request.id == id) {
            self.direct_decision_task = None;
            self.direct_decision_target = None;
            self.direct_decision_projects.clear();
            self.direct_decision_loading = None;
            self.cancel_answer_recording(cx);
            self.close_file_preview(window, cx);
            self.state.select(Some(id));
            self.detail_open = true;
            self.editor_decision = Some(id);
            self.sync_detail_visibility(window, cx);
            let draft = self.state.draft.clone();
            self.editor
                .update(cx, |editor, cx| editor.set_value(draft, window, cx));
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
            self.close_file_preview(window, cx);
            self.detail_open = true;
            self.editor_decision = Some(id);
            self.sync_detail_visibility(window, cx);
            self.editor
                .update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
            self.history.clear();
            self.history_for = None;
            self.notices.error = None;
            self.load_direct_decision(project, id, cx);
        }
        cx.notify();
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
            cx.on_next_frame(window, |view, window, cx| {
                if !view.detail_open
                    && !view.state.answer_in_flight
                    && view.focus_handle.is_focused(window)
                    && !view
                        .state
                        .visible_rows()
                        .any(|row| Some(row.request.id) == view.state.selected)
                {
                    view.segment_group_focus.focus(window, cx);
                    window.focus_next(cx);
                }
            });
        }
    }

    fn sync_aside_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.show_aside
            && self
                .state
                .selected()
                .is_some_and(|row| self.state.is_aside(row))
        {
            self.close_detail(window, cx);
            self.state.select(None);
            self.sync_answer_editor(window, cx);
            self.choice_selection = None;
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    fn close_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_answer_recording(cx);
        self.close_file_preview(window, cx);
        self.detail_open = false;
        self.sync_detail_visibility(window, cx);
    }

    /// Opens a project file the selected question links to beside it.
    fn open_project_file(
        &mut self,
        origin: (ProjectId, SeatId),
        path: &hull_core::ProjectRelativePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.state.project_names.get(&origin.0).cloned();
        let data = self.data.clone();
        self.file_preview.update(cx, |preview, cx| {
            if preview.origin() != Some(origin) {
                preview.retarget(data, Some(origin), name, cx);
            }
            preview.request_file(
                std::path::PathBuf::from(path.as_str()),
                None,
                None,
                window,
                cx,
            );
        });
    }

    fn close_file_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_preview.update(cx, |preview, cx| {
            if preview.is_open() {
                preview.close_file_viewer(window, cx);
            }
        });
    }

    fn sync_detail_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let detail_visible = self.inbox_detail_is_visible(window);
        if self.detail_visible
            && !detail_visible
            && self.detail_focus_handle.contains_focused(window, cx)
        {
            self.focus_visible_row(window, cx);
        }
        if self.detail_visible != detail_visible {
            self.detail_visible = detail_visible;
            self.schedule_detail_toast(cx);
            cx.notify();
        }
    }

    pub(crate) fn set_inline_visibility(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.inline {
            if self.detail_visible && !visible {
                self.cancel_pending_focus();
                self.cancel_answer_recording(cx);
            }
            if self.detail_visible != visible {
                self.detail_visible = visible;
                self.schedule_detail_toast(cx);
            }
        }
    }
}

impl DecisionsView {
    fn take_pending_scope_reload(&mut self) -> bool {
        std::mem::take(&mut self.scope_reload_after_answer_pending)
    }
}

const INBOX_DISCONNECTED: &str = "Hull is disconnected. Reconnect to continue.";

fn read_error(error: &ProjectLoadError) -> &'static str {
    match error {
        ProjectLoadError::Busy => "Hull is busy. Try again when it is ready.",
        ProjectLoadError::ExecutorStopped => INBOX_DISCONNECTED,
        ProjectLoadError::Runtime(_) | ProjectLoadError::TaskFailed(_) => {
            "Couldn’t refresh the Inbox."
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
) -> HashMap<(ProjectId, SeatId), (String, Option<String>)> {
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
                    .map(|seat| ((project, seat.seat), (seat.display_name, seat.icon))),
            );
        }
    }
    names
}

fn seat_name(
    project: Option<ProjectId>,
    seat: SeatId,
    names: &HashMap<(ProjectId, SeatId), (String, Option<String>)>,
) -> &str {
    match project {
        Some(project) => names
            .get(&(project, seat))
            .map_or("Unknown seat", |(name, _)| name.as_str()),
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
            let previous_focus = window.focused(cx);
            let selected = self.state.selected;
            let scope = self.project_scope;
            let request = tokio_util::sync::CancellationToken::new();
            self.row_focus_request = Some(request.clone());
            cx.on_next_frame(window, move |view, window, cx| {
                if request.is_cancelled() {
                    return;
                }
                view.row_focus_request = None;
                if view.project_scope == scope
                    && view.state.selected == selected
                    && view
                        .state
                        .visible_rows()
                        .any(|row| Some(row.request.id) == selected)
                    && window.focused(cx) == previous_focus
                    && view.focus_handle.contains_focused(window, cx)
                {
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
