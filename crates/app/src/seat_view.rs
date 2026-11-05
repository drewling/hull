//! Composed seat detail surface, independent of shell navigation.

mod presentation;
mod provider_recovery;
mod voice;

use std::{path::PathBuf, time::Duration};

use crate::voice_capture::VoiceHost;

use gpui::{Context, Entity, FocusHandle, Focusable, Subscription, Task, Window, prelude::*};
use gpui_component::input::{InputEvent, TextareaState};
use hull_core::{
    CommandId, ControlHolderId, HeldDeliveryId, HeldDeliveryRecord, RunId, RunState, SeatUsage,
    SeatView as RuntimeSeatView, UsageCoverage, ViewAvailability,
};
use hull_runtime::ControlLease;

use crate::{
    composer_pill::{ComposerPillFocusHandles, Listener},
    shell::runtime_data::{
        HeldDeliveryReview, HeldSeatMessage, ProjectSelection, RuntimeProjectData,
    },
    theme::Theme,
};

const CONTROL_REFRESH_INTERVAL: Duration = Duration::from_millis(100);
const CONTROL_REFRESH_MAX_INTERVAL: Duration = Duration::from_secs(2);
const CONTROL_CHIP_WIDTH: f32 = 156.;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SeatViewTarget {
    pub project: hull_core::ProjectId,
    pub seat: hull_core::SeatId,
    pub epoch: u64,
}

#[derive(Clone)]
struct PendingSentDraft {
    target: SeatViewTarget,
    run: RunId,
    text: String,
    voice_revision: u64,
    send_generation: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ControlPresentation {
    #[default]
    Observing,
    TakingControl,
    ControlReady,
    YouHaveControl,
    HandingBack,
    Blocked,
}

fn pending_control_send_message(seat_name: &str) -> String {
    format!("{seat_name} is finishing its turn. Send again once you have control.")
}

fn unknown_run_send_message(seat_name: &str) -> String {
    format!("Can't tell if {seat_name} is busy right now. Sending is paused.")
}

struct ControlSendFeedback {
    disabled_reason: Option<String>,
    inline_notice: Option<String>,
    notice: Option<String>,
}

fn unknown_run_blocks_send(current_run: &ViewAvailability<Option<RunId>>) -> bool {
    matches!(current_run, ViewAvailability::Unknown)
}

fn known_held_count(seat: &RuntimeSeatView) -> Option<u64> {
    match &seat.delivery.held_delivery_count {
        ViewAvailability::Available(count) => Some(*count),
        _ => None,
    }
}

fn control_send_feedback(
    control: ControlPresentation,
    is_active_task: bool,
    is_run_unknown: bool,
    seat_name: &str,
) -> ControlSendFeedback {
    let notice = is_run_unknown.then(|| unknown_run_send_message(seat_name));
    let inline_notice = (control == ControlPresentation::TakingControl && is_active_task)
        .then(|| pending_control_send_message(seat_name));
    let disabled_reason = notice.clone().or_else(|| {
        (is_active_task && control != ControlPresentation::YouHaveControl).then(|| {
            inline_notice.clone().unwrap_or_else(|| match control {
                ControlPresentation::Blocked => "Control is protected".to_owned(),
                _ => "Type a message to request control".to_owned(),
            })
        })
    });
    ControlSendFeedback {
        disabled_reason,
        inline_notice,
        notice,
    }
}

fn next_control_refresh_interval(current: Duration) -> Duration {
    current.saturating_mul(2).min(CONTROL_REFRESH_MAX_INTERVAL)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ControlActionState {
    pub presentation: ControlPresentation,
    pub can_take_control: bool,
    pub can_hand_back_control: bool,
}

#[derive(Clone, Copy)]
struct PendingControlRequest {
    command: CommandId,
    acquire_command: CommandId,
    request_id: Option<CommandId>,
    input: crate::shell::runtime_data::SeatControlRequest,
}

#[derive(Default)]
struct HeldDeliveryReviewState {
    items: Vec<HeldDeliveryReview>,
    loading: bool,
    request: u64,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeldDeliveryAction {
    Sending(HeldDeliveryId),
    Discarding(HeldDeliveryId),
}

pub(crate) struct SeatView {
    data: RuntimeProjectData,
    refresh_project_home: Option<Listener>,
    target: SeatViewTarget,
    seat: RuntimeSeatView,
    role: Option<String>,
    overflow_focus: FocusHandle,
    control: ControlPresentation,
    control_error: Option<String>,
    control_request: Option<PendingControlRequest>,
    control_lease: Option<ControlLease>,
    handback_command: Option<CommandId>,
    control_task: Option<Task<()>>,
    message_task: Option<Task<()>>,
    held_delivery: Option<HeldSeatMessage>,
    held_delivery_review: HeldDeliveryReviewState,
    held_delivery_action_busy: Option<HeldDeliveryAction>,
    held_delivery_action_error: Option<String>,
    transcript: Entity<crate::transcript::TranscriptView>,
    todo_view: Entity<crate::seat_todo_view::SeatTodoView>,
    editor: Entity<TextareaState>,
    draft_preferences_path: PathBuf,
    restoring_draft: Option<String>,
    send_blocked_placeholder: bool,
    _editor_subscription: Subscription,
    schedule_focus: FocusHandle,
    composer_focus_handles: ComposerPillFocusHandles,
    window_handle: gpui::AnyWindowHandle,
    model_picker: Entity<crate::shell::runtime_data::model_picker::ModelPicker>,
    composer_sending: bool,
    composer_send_generation: u64,
    pending_sent_draft: Option<PendingSentDraft>,
    stop_requested_for: Option<(SeatViewTarget, RunId)>,
    stop_error: Option<(SeatViewTarget, RunId, String)>,
    voice: crate::voice_capture::VoiceCapture,
    voice_model_availability: voice::VoiceModelAvailability,
    voice_target_id: hull_core::VoiceTargetId,
    voice_revision: u64,
    composer_error: Option<String>,
    provider_recovery: Option<provider_recovery::Feedback>,
    provider_recovery_busy: bool,
    provider_recovery_task: Option<Task<()>>,
    composer_notice: Option<String>,
    theme: Theme,
}

impl SeatView {
    pub(crate) fn composer_contains_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        let editor_focus = self.editor.read(cx).focus_handle(cx);
        let handles = &self.composer_focus_handles;
        [
            &editor_focus,
            &self.schedule_focus,
            &handles.project,
            &handles.seat,
            &handles.model,
            &handles.voice,
            &handles.send,
        ]
        .into_iter()
        .any(|focus| focus.is_focused(window))
            || handles
                .recovery_actions
                .iter()
                .any(|focus| focus.is_focused(window))
    }

    fn active_run(&self) -> Option<RunId> {
        match &self.seat.current_run {
            ViewAvailability::Available(Some(run)) => Some(*run),
            _ => None,
        }
    }

    fn stop_run(&mut self, target: SeatViewTarget, run: RunId, cx: &mut Context<Self>) {
        if self.target != target {
            return;
        }
        if self.stop_requested_for == Some((target, run)) {
            return;
        }
        self.stop_requested_for = Some((target, run));
        self.stop_error = None;
        let data = self.data.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.cancel_run(CommandId::new(), run).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target || this.stop_requested_for != Some((target, run)) {
                    return;
                }
                if let Err(error) = result {
                    tracing::warn!(%run, %error, "failed to stop seat run");
                    this.stop_requested_for = None;
                    this.stop_error = Some((
                        target,
                        run,
                        "Could not confirm the stop. Check the seat status and try again.".into(),
                    ));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn control_action_state(&self) -> ControlActionState {
        ControlActionState {
            presentation: self.control,
            can_take_control: match self.control {
                ControlPresentation::Observing => self.control_request_input().is_some(),
                ControlPresentation::ControlReady => {
                    self.control_request.is_some() || self.control_request_input().is_some()
                }
                ControlPresentation::Blocked => self.control_request.is_some(),
                ControlPresentation::TakingControl
                | ControlPresentation::YouHaveControl
                | ControlPresentation::HandingBack => false,
            },
            can_hand_back_control: self.control == ControlPresentation::YouHaveControl
                && self.control_lease.is_some(),
        }
    }

    pub(crate) fn control_action_state_for(
        &self,
        project: hull_core::ProjectId,
        seat: hull_core::SeatId,
    ) -> Option<ControlActionState> {
        (self.target.project == project && self.target.seat == seat)
            .then(|| self.control_action_state())
    }

    pub(crate) fn control_feedback_state(
        &self,
    ) -> (SeatViewTarget, ControlPresentation, Option<String>) {
        (self.target, self.control, self.control_error.clone())
    }

    pub(crate) fn new(
        data: RuntimeProjectData,
        refresh_project_home: Option<Listener>,
        target: SeatViewTarget,
        seat: RuntimeSeatView,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_draft_preferences_path(
            data,
            refresh_project_home,
            target,
            seat,
            theme,
            crate::voice_preferences::preferences_path(),
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)] // Keeps view setup in one path and permits isolated preference-path tests.
    fn new_with_draft_preferences_path(
        data: RuntimeProjectData,
        refresh_project_home: Option<Listener>,
        target: SeatViewTarget,
        seat: RuntimeSeatView,
        theme: &Theme,
        draft_preferences_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_draft = crate::voice_preferences::load_seat_composer_draft(
            &draft_preferences_path,
            data.data_dir(),
            target.project,
            target.seat,
        )
        .unwrap_or_else(|error| {
            tracing::warn!(%error, project = %target.project, seat = %target.seat, "failed to load seat composer draft");
            None
        })
        .unwrap_or_default();
        let transcript_data = data.clone();
        let transcript_seat = seat.clone();
        let overflow_focus = cx.focus_handle().tab_stop(true);
        let transcript = cx.new(|cx| {
            crate::transcript::TranscriptView::new(
                transcript_data,
                target,
                transcript_seat,
                window,
                cx,
            )
        });
        let todo_view =
            cx.new(|cx| crate::seat_todo_view::SeatTodoView::new(data.clone(), target, theme, cx));
        let editor = cx.new(|cx| {
            let mut editor = TextareaState::new(window, cx)
                .placeholder(format!("Message {}…", seat.display_name));
            if !initial_draft.is_empty() {
                editor.set_value(initial_draft, window, cx);
            }
            editor
        });
        let window_handle = window.window_handle();
        let editor_for_events = editor.clone();
        let editor_subscription = cx.subscribe(&editor, move |view, _, event, cx| match event {
            InputEvent::Change => {
                let raw_text = editor_for_events.read(cx).value().clone();
                let restoring_draft = view.restoring_draft.take();
                if restoring_draft.as_deref() == Some(raw_text.as_str()) {
                    cx.notify();
                    return;
                }
                view.composer_error = None;
                view.composer_notice = None;
                view.voice_revision = view.voice_revision.wrapping_add(1);
                if view.voice.state.is_active() {
                    view.cancel_voice_capture(cx);
                }
                if let Err(error) = crate::voice_preferences::save_seat_composer_draft(
                    &view.draft_preferences_path,
                    view.data.data_dir(),
                    view.target.project,
                    view.target.seat,
                    &raw_text,
                ) {
                    tracing::warn!(%error, project = %view.target.project, seat = %view.target.seat, "failed to save seat composer draft");
                }
                let text = raw_text.trim();
                if !text.is_empty()
                    && view.control == ControlPresentation::Observing
                    && matches!(
                        &view.seat.current_task,
                        ViewAvailability::Available(Some(_))
                    )
                {
                    view.take_control(cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter {
                secondary: false, ..
            } => {
                view.send_message(cx);
            }
            _ => {}
        });
        let composer_focus = editor.read(cx).focus_handle(cx);
        composer_focus.focus(window, cx);
        let provider_recovery = provider_recovery::load(&data);
        let model_picker = crate::shell::runtime_data::model_picker::create(data.clone(), cx);
        cx.observe(&model_picker, |_, _, cx| cx.notify()).detach();
        let mut view = Self {
            data,
            refresh_project_home,
            target,
            seat,
            role: None,
            overflow_focus,
            control: ControlPresentation::Observing,
            control_error: None,
            control_request: None,
            control_lease: None,
            handback_command: None,
            control_task: None,
            message_task: None,
            held_delivery: None,
            held_delivery_review: HeldDeliveryReviewState::default(),
            held_delivery_action_busy: None,
            held_delivery_action_error: None,
            transcript,
            todo_view,
            editor,
            draft_preferences_path,
            restoring_draft: None,
            send_blocked_placeholder: false,
            _editor_subscription: editor_subscription,
            schedule_focus: composer_focus,
            composer_focus_handles: ComposerPillFocusHandles {
                project: cx.focus_handle(),
                seat: cx.focus_handle(),
                model: cx.focus_handle(),
                provider_settings: cx.focus_handle(),
                model_chip_state: std::rc::Rc::new(std::cell::Cell::new(
                    crate::composer_pill::ModelChipState::Ready,
                )),
                voice: cx.focus_handle(),
                voice_cancel: cx.focus_handle(),
                voice_stop: cx.focus_handle(),
                voice_discard: cx.focus_handle(),
                send: cx.focus_handle(),
                recovery_actions: Vec::new(),
            },
            window_handle,
            model_picker,
            composer_sending: false,
            composer_send_generation: 0,
            pending_sent_draft: None,
            stop_requested_for: None,
            stop_error: None,
            voice: crate::voice_capture::VoiceCapture::default(),
            voice_model_availability: voice::VoiceModelAvailability::Available,
            voice_target_id: hull_core::VoiceTargetId::new(),
            voice_revision: 0,
            composer_error: None,
            provider_recovery,
            provider_recovery_busy: false,
            provider_recovery_task: None,
            composer_notice: None,
            theme: *theme,
        };
        if known_held_count(&view.seat) != Some(0) {
            view.load_held_delivery_review(cx);
        }
        view
    }

    pub(crate) fn set_target(
        &mut self,
        data: RuntimeProjectData,
        target: SeatViewTarget,
        seat: RuntimeSeatView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let transcript_data = data.clone();
        let transcript_seat = seat.clone();
        self.transcript.update(cx, |transcript, cx| {
            transcript.set_target(transcript_data, target, transcript_seat, window, cx);
        });
        self.todo_view.update(cx, |todo_view, cx| {
            todo_view.set_target(data.clone(), target, cx);
        });
        let target_changed = self.target != target;
        let refresh_held_review =
            target_changed || known_held_count(&self.seat) != known_held_count(&seat);
        let refresh_provider_recovery = target_changed
            || (!self.provider_recovery_busy
                && self
                    .provider_recovery
                    .as_ref()
                    .is_some_and(|recovery| recovery.blocks_send));
        if target_changed {
            self.cancel_voice_capture(cx);
            self.voice_target_id = hull_core::VoiceTargetId::new();
            self.voice_revision = 0;
            self.composer_send_generation = self.composer_send_generation.wrapping_add(1);
            self.pending_sent_draft = None;
            self.target = target;
            self.control = ControlPresentation::Observing;
            self.control_error = None;
            self.control_request = None;
            self.control_lease = None;
            self.handback_command = None;
            self.control_task = None;
            self.message_task = None;
            self.held_delivery = None;
            self.held_delivery_review.items.clear();
            self.held_delivery_review.loading = false;
            self.held_delivery_review.error = None;
            self.held_delivery_action_busy = None;
            self.held_delivery_action_error = None;
            self.stop_requested_for = None;
            self.stop_error = None;
            self.provider_recovery_busy = false;
            self.provider_recovery_task = None;
            self.composer_notice = None;
            let draft = crate::voice_preferences::load_seat_composer_draft(
                &self.draft_preferences_path,
                data.data_dir(),
                target.project,
                target.seat,
            )
            .unwrap_or_else(|error| {
                tracing::warn!(%error, project = %target.project, seat = %target.seat, "failed to load seat composer draft");
                None
            })
            .unwrap_or_default();
            self.restoring_draft = Some(draft.clone());
            self.send_blocked_placeholder = false;
            let placeholder = format!("Message {}…", seat.display_name);
            self.editor.update(cx, |editor, editor_cx| {
                editor.set_placeholder(placeholder, window, editor_cx);
                editor.set_value(draft, window, editor_cx);
            });
            self.composer_error = None;
        }
        self.data = data;
        if !target_changed && let ViewAvailability::Available(current_run) = &seat.current_run {
            if self.stop_requested_for.is_some_and(|(stop_target, run)| {
                stop_target != target || Some(run) != *current_run
            }) {
                self.stop_requested_for = None;
            }
            if self
                .stop_error
                .as_ref()
                .is_some_and(|(error_target, run, _)| {
                    *error_target != target || Some(*run) != *current_run
                })
            {
                self.stop_error = None;
            }
        }
        self.seat = seat;
        if refresh_provider_recovery && !self.provider_recovery_busy {
            self.provider_recovery = provider_recovery::load(&self.data);
        }
        self.refresh_control_presentation();
        if refresh_held_review {
            self.load_held_delivery_review(cx);
        }
        cx.notify();
    }

    pub(crate) fn set_role(&mut self, role: Option<String>, cx: &mut Context<Self>) {
        if self.role != role {
            self.role = role;
            cx.notify();
        }
    }

    pub(crate) fn refresh_transcript_for(
        &mut self,
        target: SeatViewTarget,
        cx: &mut Context<Self>,
    ) {
        if self.target != target {
            return;
        }
        self.transcript.update(cx, |transcript, cx| {
            transcript.refresh_from_durable_event(cx);
        });
    }

    pub(crate) fn apply_run_transition(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        state: RunState,
        cx: &mut Context<Self>,
    ) {
        if self.target != target || state != RunState::Completed {
            return;
        }
        let Some(pending) = self
            .pending_sent_draft
            .as_ref()
            .filter(|pending| pending.target == target && pending.run == run)
            .cloned()
        else {
            return;
        };
        self.pending_sent_draft = None;
        self.clear_submitted_draft(&pending, cx);
    }

    pub(crate) fn refresh_model_selection(
        &mut self,
        events: &[hull_core::EventEnvelope],
        cx: &mut Context<Self>,
    ) {
        self.model_picker
            .update(cx, |picker, cx| picker.refresh_for_events(events, cx));
    }

    pub(crate) fn apply_todo_plan(
        &mut self,
        target: SeatViewTarget,
        plan: Result<hull_core::TodoPlan, crate::shell::runtime_data::ProjectLoadError>,
        cx: &mut Context<Self>,
    ) {
        if self.target != target {
            return;
        }
        self.todo_view.update(cx, |todo_view, cx| {
            todo_view.apply_projection(target, plan, cx);
        });
    }

    fn refresh_control_presentation(&mut self) {
        if self.control_lease.is_some() {
            self.control = ControlPresentation::YouHaveControl;
        } else if let Some(request) = self.control_request {
            if matches!(self.seat.current_run, ViewAvailability::Available(None)) {
                if request.input.generation.is_some() {
                    // The original run has drained. Keep the persisted request protected,
                    // but require an explicit confirmation against the now-idle seat.
                    self.control_request = None;
                }
                self.control = ControlPresentation::ControlReady;
            } else {
                self.control = match self.seat.delivery.quiescence {
                    hull_core::QuiescenceState::Quiescent => ControlPresentation::ControlReady,
                    hull_core::QuiescenceState::Blocked => ControlPresentation::Blocked,
                    _ => ControlPresentation::TakingControl,
                };
            }
        }
    }

    pub(crate) fn attach_started_run(
        &mut self,
        started: crate::shell::runtime_data::StartedRun,
        authored_message: Option<hull_core::Message>,
        cx: &mut Context<Self>,
    ) {
        if started.project != self.target.project || started.owner != self.target.seat {
            return;
        }
        self.transcript.update(cx, |transcript, cx| {
            transcript.attach_started_run(started, authored_message, cx);
        });
        cx.notify();
    }

    pub(crate) fn set_theme(&mut self, theme: &Theme, cx: &mut Context<Self>) {
        self.theme = *theme;
        self.transcript.update(cx, |transcript, cx| {
            transcript.set_theme(theme, cx);
        });
        self.todo_view.update(cx, |todo_view, cx| {
            todo_view.set_theme(theme, cx);
        });
        cx.notify();
    }

    fn run_provider_recovery_action(
        &mut self,
        action: provider_recovery::Action,
        restore_focus: bool,
        cx: &mut Context<Self>,
    ) {
        if self.provider_recovery_busy {
            return;
        }
        let target = self.target;
        let data = self.data.clone();
        let window_handle = self.window_handle;
        let editor = self.editor.clone();
        let provider_name = action.provider_name();
        let previously_blocked = self
            .provider_recovery
            .as_ref()
            .is_some_and(|recovery| recovery.blocks_send);
        self.provider_recovery_busy = true;
        self.provider_recovery = Some(provider_recovery::Feedback {
            message: match &action {
                provider_recovery::Action::Connect { .. } => {
                    format!("Connecting to {provider_name}…")
                }
                provider_recovery::Action::UseRoute { .. } => {
                    format!("Selecting {provider_name} for new work…")
                }
                provider_recovery::Action::Refresh { .. } => {
                    "Refreshing provider settings…".to_owned()
                }
            },
            action_label: String::new(),
            actions: vec![action.clone()],
            blocks_send: true,
        });
        self.provider_recovery_task = Some(cx.spawn(async move |this, cx| {
            let result = provider_recovery::perform_action(data.clone(), action.clone()).await;
            let keep_send_blocked = previously_blocked
                && matches!(
                    &result,
                    provider_recovery::OperationResult::Connected(Ok(
                        hull_runtime::ProviderConnectOutcome::ConnectedButNotSelected { .. }
                    ))
                );
            let updated = this.update(cx, |this, cx| {
                if this.target != target {
                    return false;
                }
                this.provider_recovery_busy = false;
                let options = data.provider_connection_options().unwrap_or_default();
                let mut recovery = match result {
                    provider_recovery::OperationResult::Connected(Ok(outcome)) => Some(
                        provider_recovery::connect_outcome(outcome, &options, provider_name),
                    ),
                    provider_recovery::OperationResult::Selected(Ok(outcome)) => {
                        Some(provider_recovery::selection_outcome(
                            outcome,
                            &options,
                            provider_name,
                            &data.provider_recovery_status(),
                        ))
                    }
                    provider_recovery::OperationResult::Refreshed(Ok(())) => {
                        provider_recovery::load(&data)
                    }
                    provider_recovery::OperationResult::Connected(Err(error))
                    | provider_recovery::OperationResult::Selected(Err(error))
                    | provider_recovery::OperationResult::Refreshed(Err(error)) => {
                        Some(provider_recovery::operation_error(error, action.clone()))
                    }
                };
                if keep_send_blocked && let Some(recovery) = recovery.as_mut() {
                    recovery.blocks_send = true;
                }
                this.provider_recovery = recovery;
                if this.provider_recovery.is_none() {
                    this.provider_recovery =
                        Some(provider_recovery::success_feedback(&action, provider_name));
                }
                cx.notify();
                true
            });
            if restore_focus && updated.unwrap_or(false) {
                let _ = window_handle.update(cx, |_, window, cx| {
                    editor.read(cx).focus_handle(cx).focus(window, cx);
                });
            }
        }));
        cx.notify();
    }

    pub(crate) fn take_control(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.control_request {
            self.control_error = None;
            if let Some(request_id) = pending.request_id {
                self.acquire_control(request_id, pending.acquire_command, pending.input, cx);
            } else {
                self.send_control_request(pending, cx);
            }
            return;
        }
        let Some(request) = self.control_request_input() else {
            self.control = ControlPresentation::Blocked;
            self.control_error = Some("Seat control is unavailable for this seat.".to_owned());
            cx.notify();
            return;
        };
        let pending = PendingControlRequest {
            command: CommandId::new(),
            acquire_command: CommandId::new(),
            request_id: None,
            input: request,
        };
        self.control_request = Some(pending);
        self.send_control_request(pending, cx);
    }

    fn send_control_request(&mut self, pending: PendingControlRequest, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let target = self.target;
        self.control = ControlPresentation::TakingControl;
        self.control_error = None;
        self.control_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .request_seat_control(pending.command, pending.input)
                .await;
            let should_watch_drain = this.update(cx, |this, cx| {
                if this.target != target {
                    return false;
                }
                let request_id = match result {
                    Ok(request_id) => request_id,
                    Err(error) => {
                        this.control = ControlPresentation::Blocked;
                        this.control_error = Some(format!(
                            "Could not start the control request. Try again. {error}"
                        ));
                        cx.notify();
                        return false;
                    }
                };
                this.control_request = Some(PendingControlRequest {
                    request_id: Some(request_id),
                    ..pending
                });
                this.refresh_control_presentation();
                cx.notify();
                pending.input.generation.is_some()
                    && this.control == ControlPresentation::TakingControl
                    && this.control_request.is_some()
            });
            if !should_watch_drain.unwrap_or(false) {
                return;
            }
            let mut refresh_interval = CONTROL_REFRESH_INTERVAL;
            loop {
                cx.background_executor().timer(refresh_interval).await;
                let outcome = data
                    .load_project(ProjectSelection::new(target.project, CommandId::new()))
                    .await;
                let seat = match outcome.result {
                    Ok(snapshot) => snapshot
                        .seats
                        .into_iter()
                        .find(|seat| seat.seat == target.seat),
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.target == target
                                && this.control_request.is_some()
                                && this.control == ControlPresentation::TakingControl
                            {
                                this.control_error = Some(format!(
                                    "Could not check whether {} has finished. Retrying. {error}",
                                    this.seat.display_name
                                ));
                                cx.notify();
                            }
                        });
                        refresh_interval = next_control_refresh_interval(refresh_interval);
                        continue;
                    }
                };
                let Some(seat) = seat else {
                    let _ = this.update(cx, |this, cx| {
                        if this.target == target {
                            this.control = ControlPresentation::Blocked;
                            this.control_error =
                                Some("This seat is no longer available in the project.".to_owned());
                            cx.notify();
                        }
                    });
                    break;
                };
                let keep_watching = this
                    .update(cx, |this, cx| {
                        if this.target != target || this.control_request.is_none() {
                            return false;
                        }
                        let previous = this.control;
                        let had_control_error = this.control_error.take().is_some();
                        this.seat = seat;
                        this.refresh_control_presentation();
                        if this.control != previous || had_control_error {
                            cx.notify();
                        }
                        this.control == ControlPresentation::TakingControl
                    })
                    .unwrap_or(false);
                if !keep_watching {
                    break;
                }
                refresh_interval = next_control_refresh_interval(refresh_interval);
            }
        }));
        cx.notify();
    }

    pub(crate) fn hand_back(&mut self, cx: &mut Context<Self>) {
        let Some(lease) = self.control_lease.take() else {
            return;
        };
        let data = self.data.clone();
        let target = self.target;
        self.control = ControlPresentation::HandingBack;
        self.control_error = None;
        let command = self.handback_command.unwrap_or_else(CommandId::new);
        self.handback_command = Some(command);
        self.control_task = Some(cx.spawn(async move |this, cx| {
            let result = data.handback_seat_control(command, lease.clone()).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                match result {
                    Ok(()) => {
                        this.control_lease = None;
                        this.control_request = None;
                        this.handback_command = None;
                        this.control = ControlPresentation::Observing;
                    }
                    Err(error) => {
                        this.control_lease = Some(lease);
                        this.control = ControlPresentation::YouHaveControl;
                        this.control_error = Some(format!(
                            "Could not hand back control. You still have control of this seat. {error}"
                        ));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn control_request_input(&self) -> Option<crate::shell::runtime_data::SeatControlRequest> {
        let generation = match (&self.seat.current_run, &self.seat.generation) {
            (ViewAvailability::Available(Some(_)), ViewAvailability::Available(generation)) => {
                *generation
            }
            (ViewAvailability::Available(None), _) => None,
            _ => return None,
        };
        let control_revision = match &self.seat.delivery.control_revision {
            ViewAvailability::Available(revision) => *revision,
            _ => return None,
        };
        Some(crate::shell::runtime_data::SeatControlRequest {
            project: self.target.project,
            seat: self.target.seat,
            generation,
            control_revision,
            holder: ControlHolderId::new(),
        })
    }

    fn acquire_control(
        &mut self,
        request_id: CommandId,
        command: CommandId,
        request: crate::shell::runtime_data::SeatControlRequest,
        cx: &mut Context<Self>,
    ) {
        let data = self.data.clone();
        let target = self.target;
        self.control = ControlPresentation::TakingControl;
        self.control_error = None;
        self.control_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .acquire_seat_control(command, request_id, request)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                match result {
                    Ok(acquisition) => {
                        this.control_lease = acquisition.lease;
                        this.control_error = None;
                        this.control = if this.control_lease.is_some() {
                            this.composer_error = None;
                            ControlPresentation::YouHaveControl
                        } else {
                            if let Some(mut pending) = this.control_request {
                                pending.acquire_command = CommandId::new();
                                this.control_request = Some(pending);
                            }
                            ControlPresentation::Blocked
                        };
                    }
                    Err(error) => {
                        this.control = ControlPresentation::Blocked;
                        this.control_error = Some(format!(
                            "Could not take control. The seat remains protected. Try again. {error}"
                        ));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn task_title(&self) -> &str {
        match &self.seat.current_task {
            ViewAvailability::Available(Some(task)) => &task.title,
            _ => &self.seat.display_name,
        }
    }

    fn model_label(&self) -> Option<&str> {
        model_label(&self.seat)
    }

    fn cost_label(&self) -> Option<String> {
        cost_label(&self.seat.usage)
    }

    fn send_message(&mut self, cx: &mut Context<Self>) {
        let submitted_draft = self.editor.read(cx).value().to_string();
        let message = submitted_draft.trim().to_owned();
        if message.is_empty() || self.composer_sending || self.voice.state.is_active() {
            return;
        }
        if unknown_run_blocks_send(&self.seat.current_run) {
            cx.notify();
            return;
        }
        let model_picker = self.model_picker.read(cx);
        let model_blocker = model_picker
            .submission_blocker()
            .or_else(|| model_picker.first_load_blocker());
        if let Some(reason) = model_blocker {
            self.composer_error = Some(reason.to_owned());
            cx.notify();
            return;
        }
        if matches!(self.seat.current_task, ViewAvailability::Available(Some(_)))
            && self.control != ControlPresentation::YouHaveControl
        {
            return;
        }
        let run = RunId::new();
        self.record_pending_sent_draft(self.target, run, submitted_draft);
        self.composer_sending = true;
        self.composer_error = None;
        self.composer_notice = None;
        let data = self.data.clone();
        let seat = self.seat.clone();
        let target = self.target;
        let submitted_run = run;
        let window_handle = self.window_handle;
        self.message_task = Some(cx.spawn(async move |this, cx| {
            let result = data.send_seat_message(seat, message, submitted_run).await;
            let _ = window_handle.update(cx, |_, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.target != target {
                        return;
                    }
                    this.apply_send_result(result, submitted_run, cx);
                });
            });
        }));
        cx.notify();
    }

    fn record_pending_sent_draft(&mut self, target: SeatViewTarget, run: RunId, text: String) {
        self.composer_send_generation = self.composer_send_generation.wrapping_add(1);
        self.pending_sent_draft = Some(PendingSentDraft {
            target,
            run,
            text,
            voice_revision: self.voice_revision,
            send_generation: self.composer_send_generation,
        });
    }

    fn apply_send_result(
        &mut self,
        result: Result<crate::shell::runtime_data::SeatMessageResult, String>,
        run: RunId,
        cx: &mut Context<Self>,
    ) {
        self.composer_sending = false;
        match result {
            Ok(crate::shell::runtime_data::SeatMessageResult::Started(started)) => {
                if let Some(pending) = self
                    .pending_sent_draft
                    .as_mut()
                    .filter(|pending| pending.run == run)
                {
                    pending.run = started.run;
                }
                self.attach_started_run(started, None, cx);
            }
            Ok(crate::shell::runtime_data::SeatMessageResult::Compacted) => {
                self.discard_pending_sent_draft(run);
                self.composer_notice = Some(
                    "Context compacted. Future responses will use the saved summary.".to_owned(),
                );
            }
            Ok(crate::shell::runtime_data::SeatMessageResult::Held) => {
                self.discard_pending_sent_draft(run);
                self.composer_error =
                    Some("Message saved and waiting for delivery to resume.".to_owned());
                self.load_held_delivery_review(cx);
            }
            Ok(crate::shell::runtime_data::SeatMessageResult::HeldForSeat(held)) => {
                let pending = self
                    .pending_sent_draft
                    .take()
                    .filter(|pending| pending.run == run);
                if let Some(pending) = pending {
                    self.clear_submitted_draft(&pending, cx);
                }
                self.held_delivery = Some(held);
                self.composer_error =
                    Some("Message saved and waiting for delivery to resume.".to_owned());
                self.load_held_delivery_review(cx);
            }
            Err(error) => {
                self.discard_pending_sent_draft(run);
                self.composer_error = Some(error);
            }
        }
        cx.notify();
    }

    fn discard_pending_sent_draft(&mut self, run: RunId) {
        if self
            .pending_sent_draft
            .as_ref()
            .is_some_and(|pending| pending.run == run)
        {
            self.pending_sent_draft = None;
        }
    }

    fn submit_held_delivery(
        &mut self,
        delivery: HeldDeliveryId,
        revision: u64,
        cx: &mut Context<Self>,
    ) {
        if self.held_delivery_action_busy.is_some()
            || self.control != ControlPresentation::Observing
            || unknown_run_blocks_send(&self.seat.current_run)
        {
            return;
        }
        let Some(held) = self
            .held_delivery
            .as_ref()
            .filter(|held| {
                held.delivery == delivery
                    && held.revision == revision
                    && held.seat == self.target.seat
            })
            .cloned()
        else {
            return;
        };
        let data = self.data.clone();
        let target = self.target;
        let window_handle = self.window_handle;
        self.held_delivery_action_busy = Some(HeldDeliveryAction::Sending(delivery));
        self.composer_error = None;
        self.message_task = Some(cx.spawn(async move |this, cx| {
            let result = data.submit_held_seat_message(held).await;
            let _ = window_handle.update(cx, |_, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.target != target
                        || this.held_delivery_action_busy
                            != Some(HeldDeliveryAction::Sending(delivery))
                    {
                        return;
                    }
                    this.held_delivery_action_busy = None;
                    match result {
                        Ok(started) => {
                            this.held_delivery = None;
                            this.remove_held_delivery_review(delivery);
                            this.attach_started_run(started, None, cx);
                        }
                        Err(error) => this.composer_error = Some(error),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn load_held_delivery_review(&mut self, cx: &mut Context<Self>) {
        self.held_delivery_review.request = self.held_delivery_review.request.wrapping_add(1);
        let request = self.held_delivery_review.request;
        let target = self.target;
        let data = self.data.clone();
        self.held_delivery_review.loading = true;
        self.held_delivery_review.error = None;
        cx.spawn(async move |this, cx| {
            let result = data.held_delivery_review(target.seat).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target || this.held_delivery_review.request != request {
                    return;
                }
                this.held_delivery_review.loading = false;
                match result {
                    Ok(items) => this.held_delivery_review.items = items,
                    Err(error) => this.held_delivery_review.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn discard_held_delivery(&mut self, record: HeldDeliveryRecord, cx: &mut Context<Self>) {
        if self.held_delivery_action_busy.is_some()
            || record.project != self.target.project
            || record.seat != self.target.seat
        {
            return;
        }
        let target = self.target;
        let delivery = record.id;
        let data = self.data.clone();
        self.held_delivery_action_busy = Some(HeldDeliveryAction::Discarding(delivery));
        self.held_delivery_action_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.discard_held_delivery(record).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target
                    || this.held_delivery_action_busy
                        != Some(HeldDeliveryAction::Discarding(delivery))
                {
                    return;
                }
                this.held_delivery_action_busy = None;
                match result {
                    Ok(()) => this.remove_held_delivery_review(delivery),
                    Err(error) => this.held_delivery_action_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_held_delivery_review(&mut self, delivery: HeldDeliveryId) {
        let before = self.held_delivery_review.items.len();
        self.held_delivery_review
            .items
            .retain(|item| item.record.id != delivery);
        if self.held_delivery_review.items.len() != before
            && let ViewAvailability::Available(count) = &mut self.seat.delivery.held_delivery_count
        {
            *count = count.saturating_sub(1);
        }
        if self
            .held_delivery
            .as_ref()
            .is_some_and(|held| held.delivery == delivery)
        {
            self.held_delivery = None;
        }
    }

    fn clear_submitted_draft(&self, pending: &PendingSentDraft, cx: &mut Context<Self>) {
        if self.target != pending.target
            || self.composer_send_generation != pending.send_generation
            || self.voice_revision != pending.voice_revision
            || self.voice.state.is_active()
            || self.editor.read(cx).value().as_str() != pending.text
        {
            return;
        }

        let entity = cx.entity();
        let editor = self.editor.clone();
        let window_handle = self.window_handle;
        let pending = pending.clone();
        cx.defer(move |cx| {
            let result = window_handle.update(cx, |_, window, cx| {
                let text_matches = editor.update(cx, |editor, editor_cx| {
                    gpui::EntityInputHandler::marked_text_range(editor, window, editor_cx).is_none()
                        && editor.value().as_str() == pending.text
                });
                if !text_matches {
                    return;
                }

                let can_clear = entity.update(cx, |view, _| {
                    view.target == pending.target
                        && view.composer_send_generation == pending.send_generation
                        && view.voice_revision == pending.voice_revision
                        && !view.voice.state.is_active()
                });
                if can_clear {
                    entity.update(cx, |view, _| view.clear_voice_draft_after_completion());
                    editor.update(cx, |editor, editor_cx| {
                        editor.set_value(String::new(), window, editor_cx);
                    });
                }
            });
            if let Err(error) = result {
                tracing::warn!(%error, "Seat composer window was unavailable after run completion");
            }
        });
    }

    fn clear_voice_draft_after_completion(&mut self) {
        self.voice.state = crate::voice_capture::VoiceState::Idle;
        self.voice.context = None;
        self.voice.reset_draft();
    }
}

fn model_label(seat: &RuntimeSeatView) -> Option<&str> {
    match &seat.route_label {
        ViewAvailability::Available(Some(label)) if !label.trim().is_empty() => Some(label),
        _ => None,
    }
}

fn cost_label(availability: &ViewAvailability<SeatUsage>) -> Option<String> {
    let ViewAvailability::Available(usage) = availability else {
        return None;
    };
    if usage.costs.is_empty() || usage.cost_coverage == UsageCoverage::Unknown {
        return None;
    }
    let amounts = usage
        .costs
        .iter()
        .map(|amount| {
            format!(
                "{} {}.{:06}",
                amount.currency.as_str(),
                amount.micros / 1_000_000,
                amount.micros % 1_000_000
            )
        })
        .collect::<Vec<_>>()
        .join(" · ");
    Some(match usage.cost_coverage {
        UsageCoverage::Complete => format!("Cost {amounts}"),
        UsageCoverage::Partial => format!("At least {amounts}"),
        UsageCoverage::Unknown => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{StreamExt, stream};
    use gpui::{Modifiers, Render, div};
    use hull_core::{
        Actor, AttemptId, ContentBlock, ContentHash, DeliveryGuardState, DeliveryPolicy,
        HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryReason, Message, MessageId,
        ProjectRelativePath, QueueItemId, Role, RunId, RunState, Scope, SourceRevision,
        ViewAvailability,
    };
    use hull_runtime::Store;
    use hull_runtime::{
        Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
        ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
        RouteCapabilities, RouteId,
    };
    use hull_runtime::{
        DeliverSeatMessageInput, ProviderRegistration, Runtime, RuntimeCommand,
        SeatMessageDelivery, SeatMessageExecution, ShutdownMode, SubmitHeldDeliveryInput,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::{cell::RefCell, rc::Rc};
    use tempfile::TempDir;
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;

    struct SeatViewFocusHarness {
        view: Entity<SeatView>,
    }

    impl Render for SeatViewFocusHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().flex().flex_col().child(self.view.clone())
        }
    }

    fn send_test_fixture(
        root: &std::path::Path,
        executor: &tokio::runtime::Runtime,
    ) -> (
        Runtime,
        RuntimeProjectData,
        SeatViewTarget,
        hull_core::SeatView,
    ) {
        let runtime = Runtime::new(
            Store::open(root.join("hull.sqlite")).unwrap(),
            root.join("artifacts"),
            vec![],
            vec![],
        )
        .unwrap();
        let project = hull_core::ProjectId::new();
        let seat_id = hull_core::SeatId::new();
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Seat view test project".into(),
                root: Some(root.to_owned()),
            }))
            .unwrap();
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat: seat_id,
                name: "Builder".into(),
                role: "implementer".into(),
            }))
            .unwrap();
        let seat = executor
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap()
            .seats
            .remove(0);
        let data = RuntimeProjectData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            project,
            "Seat view test project",
        );
        let target = SeatViewTarget {
            project,
            seat: seat_id,
            epoch: 1,
        };
        (runtime, data, target, seat)
    }

    #[gpui::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This verifies cleanup and preservation across sequential send outcomes and newer composer or voice work."
    )]
    fn seat_send_clears_only_after_completed_run_and_preserves_newer_draft(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        let root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
        let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let (harness, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx)
            });
            SeatViewFocusHarness { view }
        });
        let view = window.update(|_, cx| harness.read(cx).view.clone());
        let failed_run = RunId::new();

        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.editor.update(cx, |editor, editor_cx| {
                    editor.set_value("spoken words", window, editor_cx);
                });
                view.composer_sending = true;
                view.voice.state = crate::voice_capture::VoiceState::Draft;
                view.voice.previous_text = Some("prior draft".to_owned());
                view.voice.inserted_text = Some("spoken words".to_owned());
            });
        });
        window.run_until_parked();
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.record_pending_sent_draft(target, failed_run, "spoken words".to_owned());
                view.apply_send_result(Err("temporary send failure".to_owned()), failed_run, cx);
                assert!(matches!(
                    view.voice.state,
                    crate::voice_capture::VoiceState::Draft
                ));
                assert_eq!(view.editor.read(cx).value(), "spoken words");
                assert_eq!(view.voice.previous_text.as_deref(), Some("prior draft"));
                assert_eq!(view.voice.inserted_text.as_deref(), Some("spoken words"));

                view.composer_sending = true;
                view.apply_send_result(
                    Ok(crate::shell::runtime_data::SeatMessageResult::Compacted),
                    failed_run,
                    cx,
                );

                assert_eq!(view.editor.read(cx).value(), "spoken words");
                assert!(!view.composer_sending);
                assert!(matches!(
                    view.voice.state,
                    crate::voice_capture::VoiceState::Draft
                ));
                assert_eq!(view.voice.previous_text.as_deref(), Some("prior draft"));
                assert_eq!(view.voice.inserted_text.as_deref(), Some("spoken words"));
                assert!(view.voice.context.is_none());

                let completed_run = RunId::new();
                view.record_pending_sent_draft(target, completed_run, "spoken words".to_owned());
                view.apply_run_transition(target, completed_run, RunState::Failed, cx);
                assert_eq!(view.editor.read(cx).value(), "spoken words");
                view.apply_run_transition(target, completed_run, RunState::Completed, cx);
            });
        });
        window.run_until_parked();
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                assert_eq!(view.editor.read(cx).value(), "");
                assert!(matches!(
                    view.voice.state,
                    crate::voice_capture::VoiceState::Idle
                ));
                assert!(view.voice.previous_text.is_none());
                assert!(view.voice.inserted_text.is_none());
                assert!(view.voice.context.is_none());
            });
        });

        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.editor.update(cx, |editor, editor_cx| {
                    editor.set_value("submitted text", window, editor_cx);
                });
            });
        });
        window.run_until_parked();
        let edited_run = RunId::new();
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.record_pending_sent_draft(target, edited_run, "submitted text".to_owned());
                view.editor.update(cx, |editor, editor_cx| {
                    editor.set_value("newer draft", window, editor_cx);
                });
            });
        });
        window.run_until_parked();
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_run_transition(target, edited_run, RunState::Completed, cx);
            });
        });
        window.run_until_parked();
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                assert_eq!(view.editor.read(cx).value(), "newer draft");
            });
        });

        let voice_run = RunId::new();
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.editor.update(cx, |editor, editor_cx| {
                    editor.set_value("submitted before capture", window, editor_cx);
                });
            });
        });
        window.run_until_parked();
        window.update(|_, cx| {
            view.update(cx, |view, _| {
                view.record_pending_sent_draft(
                    target,
                    voice_run,
                    "submitted before capture".to_owned(),
                );
            });
        });
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_run_transition(target, voice_run, RunState::Completed, cx);
                view.voice.state = crate::voice_capture::VoiceState::Starting;
            });
        });
        window.run_until_parked();
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                assert_eq!(view.editor.read(cx).value(), "submitted before capture");
                assert!(matches!(
                    view.voice.state,
                    crate::voice_capture::VoiceState::Starting
                ));
            });
        });

        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }

    #[gpui::test]
    fn unknown_run_blocks_send_and_preserves_the_draft(test_cx: &mut gpui::TestAppContext) {
        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        let root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
        let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let (harness, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx)
            });
            SeatViewFocusHarness { view }
        });
        let view = window.update(|_, cx| harness.read(cx).view.clone());

        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.seat.current_run = ViewAvailability::Unknown;
                view.editor.update(cx, |editor, editor_cx| {
                    editor.set_value("keep this draft", window, editor_cx);
                });
                view.send_message(cx);

                assert_eq!(view.editor.read(cx).value(), "keep this draft");
                assert!(!view.composer_sending);
                assert!(view.message_task.is_none());
            });
        });

        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }

    #[gpui::test]
    fn seat_send_waits_for_initial_model_selection(test_cx: &mut gpui::TestAppContext) {
        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        let root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
        let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let (harness, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx)
            });
            SeatViewFocusHarness { view }
        });
        let view = window.update(|_, cx| harness.read(cx).view.clone());

        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                let data = view.data.clone();
                let seat = view.target.seat;
                view.model_picker.update(cx, |picker, cx| {
                    picker.set_target(data, Some(seat), cx);
                });
                view.editor.update(cx, |editor, editor_cx| {
                    editor.set_value("keep this draft", window, editor_cx);
                });

                assert_eq!(
                    view.model_picker.read(cx).first_load_blocker(),
                    Some("Waiting for the model to load.")
                );
                view.send_message(cx);

                assert_eq!(view.editor.read(cx).value(), "keep this draft");
                assert!(!view.composer_sending);
                assert!(view.message_task.is_none());
            });

            window.draw(cx).clear(cx);
            let send_disabled = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|snapshot| {
                    snapshot.role() == Some(gpui::Role::Button)
                        && snapshot
                            .label()
                            .is_some_and(|label| label.starts_with("Send message unavailable:"))
                })
                .map(|snapshot| snapshot.disabled());
            assert_eq!(send_disabled, Some(Some(true)));
        });

        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }

    struct GatedSeatProvider {
        started: Arc<Notify>,
        release: Arc<Notify>,
        calls: Arc<AtomicUsize>,
        cancelled_streams: Arc<AtomicUsize>,
    }

    struct GatedStreamDrop {
        cancelled_streams: Arc<AtomicUsize>,
        completed: bool,
    }

    impl Drop for GatedStreamDrop {
        fn drop(&mut self) {
            if !self.completed {
                self.cancelled_streams.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    impl Provider for GatedSeatProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let started = self.started.clone();
            let release = self.release.clone();
            let calls = self.calls.clone();
            let cancelled_streams = self.cancelled_streams.clone();
            Box::pin(async move {
                if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                    started.notify_one();
                    return Ok(Box::pin(stream::iter(vec![
                        Ok(ProviderEvent::TextDelta("held input accepted".into())),
                        Ok(ProviderEvent::Completed),
                    ])) as ProviderStream);
                }
                let in_progress =
                    stream::iter(vec![Ok(ProviderEvent::TextDelta("active response".into()))]);
                let completion = stream::once(async move {
                    let mut stream_drop = GatedStreamDrop {
                        cancelled_streams,
                        completed: false,
                    };
                    started.notify_one();
                    release.notified().await;
                    stream_drop.completed = true;
                    Ok(ProviderEvent::Completed)
                });
                Ok(Box::pin(in_progress.chain(completion)) as ProviderStream)
            })
        }
    }

    fn takeover_test_route() -> Route {
        Route::new(
            RouteId::from("seat-takeover-test-route"),
            ProviderId::from("seat-takeover-test-provider"),
            "https://example.invalid",
            "fixture-model",
            None,
            RouteCapabilities {
                required: CapabilityRequirements::from_iter([Capability::Streaming]),
                available: CapabilityAvailability::from_iter([Capability::Streaming]),
            },
        )
    }

    #[gpui::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This verifies rendered seat actions against durable Runtime control and delivery behavior."
    )]
    async fn taking_control_protects_held_delivery_until_handback_and_replays_once(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();

        let directory = TempDir::new().unwrap();
        let artifact_root = directory.path().join("artifacts");
        let database = directory.path().join("hull.sqlite3");
        let project = hull_core::ProjectId::new();
        let seat_id = hull_core::SeatId::new();
        let task = hull_core::TaskId::new();
        let delivery = HeldDeliveryId::new();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let provider_started = Arc::new(Notify::new());
        let provider_release = Arc::new(Notify::new());
        let cancelled_streams = Arc::new(AtomicUsize::new(0));
        let store = Store::open(&database).unwrap();
        let runtime = Runtime::new(
            store.clone(),
            &artifact_root,
            vec![takeover_test_route()],
            vec![ProviderRegistration {
                id: ProviderId::from("seat-takeover-test-provider"),
                name: "seat-takeover-fixture".into(),
                adapter: Arc::new(GatedSeatProvider {
                    started: provider_started.clone(),
                    release: provider_release.clone(),
                    calls: provider_calls.clone(),
                    cancelled_streams: cancelled_streams.clone(),
                }),
            }],
        )
        .unwrap();
        tokio_runtime
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Control proof".into(),
                root: Some(directory.path().to_owned()),
            }))
            .unwrap();
        tokio_runtime
            .block_on(runtime.submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat: seat_id,
                name: "Builder".into(),
                role: "implementer".into(),
            }))
            .unwrap();
        tokio_runtime
            .block_on(runtime.submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "Active work".into(),
                queue_item: QueueItemId::new(),
                owner: seat_id,
            }))
            .unwrap();
        tokio_runtime
            .block_on(runtime.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat_id,
                None,
                0,
                DeliveryPolicy::Paused,
            ))
            .unwrap();
        tokio_runtime
            .block_on(runtime.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat_id,
                None,
                1,
                DeliveryPolicy::Automatic,
            ))
            .unwrap();

        let run = hull_core::RunId::new();
        let initial_generate = {
            let runtime = runtime.clone();
            tokio_runtime.spawn(async move {
                runtime
                    .submit(RuntimeCommand::Generate {
                        command_id: CommandId::new(),
                        run,
                        attempt: AttemptId::new(),
                        task,
                        scope: Scope::new(project, None, None).unwrap(),
                        owner: seat_id,
                        route: RouteId::from("seat-takeover-test-route"),
                        route_source: SourceRevision::new(
                            ProjectRelativePath::new("routes/takeover.toml").unwrap(),
                            ContentHash::sha256(b"seat takeover fixture route"),
                        ),
                        messages: Vec::new(),
                        effort: None,
                        max_output_tokens: Some(8),
                    })
                    .await
            })
        };
        tokio_runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(10), provider_started.notified()).await
            })
            .expect("fake provider entered its active stream within 10 seconds");

        let snapshot = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        let seat = snapshot.seats[0].clone();
        assert!(matches!(
            &seat.current_run,
            ViewAvailability::Available(Some(active_run)) if *active_run == run
        ));
        assert!(matches!(
            &seat.current_task,
            ViewAvailability::Available(Some(current_task)) if current_task.id == task
        ));
        let target = SeatViewTarget {
            project,
            seat: seat_id,
            epoch: 1,
        };
        let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
            runtime.clone(),
            tokio_runtime.handle().clone(),
            project,
            "Control proof",
        );
        let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let seat_view_slot = Rc::new(RefCell::new(None));
        let slot = seat_view_slot.clone();
        let (_root, test_cx) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx)
            });
            *slot.borrow_mut() = Some(view.clone());
            SeatViewFocusHarness { view }
        });
        let view = seat_view_slot
            .borrow()
            .clone()
            .expect("seat view was created with the focus harness");
        view.update_in(test_cx, |view, _, cx| {
            view.apply_todo_plan(
                target,
                Ok(hull_core::TodoPlan {
                    project,
                    seat: seat_id,
                    revision: 1,
                    items: vec![hull_core::TodoItem {
                        id: hull_core::TodoItemId::new(),
                        title: "Verify handback".into(),
                        status: hull_core::TodoStatus::Pending,
                        blocked_reason: None,
                    }],
                }),
                cx,
            );
        });
        test_cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            test_cx.debug_bounds("seat-view-stop-run").is_some(),
            "an active seat run exposes its Stop control"
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        // Ordinary message typing still requests control.
        test_cx.simulate_input("hello");
        test_cx
            .condition(&view, |view, _| {
                view.control_request
                    .is_some_and(|request| request.request_id.is_some())
            })
            .await;
        view.update_in(test_cx, |view, window, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("hello", window, cx);
            });
        });
        test_cx.update(|_, cx| {
            assert_eq!(
                view.read(cx).editor.read(cx).value(),
                "hello",
                "typing into the focused composer preserves the unsent draft"
            );
        });

        view.update_in(test_cx, |view, window, cx| {
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
        test_cx.simulate_keystrokes("enter");
        test_cx.update(|_, cx| {
            let draft = view.read(cx).editor.read(cx).value();
            assert_eq!(
                draft.trim(),
                "hello",
                "pending-control Enter keeps the typed draft and newline semantics"
            );
            assert_eq!(
                provider_calls.load(Ordering::SeqCst),
                1,
                "pending-control Enter does not submit another message"
            );
        });
        let editor_focus = test_cx.update(|_, cx| view.read(cx).editor.read(cx).focus_handle(cx));
        test_cx.update(|window, _| {
            assert!(
                editor_focus.is_focused(window),
                "SeatView chat editor starts focused"
            );
        });
        let mut refresh_focused = false;
        for _ in 0..24 {
            let is_refresh_focused = test_cx.update(|window, _| {
                gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .any(|snapshot| {
                        snapshot.label() == Some("Refresh")
                            && snapshot.role() == Some(gpui::Role::Button)
                            && snapshot.focused() == Some(true)
                    })
            });
            if is_refresh_focused {
                refresh_focused = true;
                break;
            }
            test_cx.update(gpui::Window::focus_prev);
        }
        assert!(
            refresh_focused,
            "Tab order reaches the semantic Refresh button"
        );
        test_cx.update(gpui::Window::focus_prev);
        let work_plan_focused = test_cx.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|snapshot| snapshot.focused() == Some(true))
                .map(|snapshot| (snapshot.label().map(str::to_owned), snapshot.role()))
        });
        assert_eq!(
            work_plan_focused,
            Some((
                Some("Expand work plan".to_owned()),
                Some(gpui::Role::Button)
            )),
            "reverse traversal from Refresh reaches the semantic Work plan button"
        );
        let space = gpui::Keystroke::parse("space").expect("valid Space key");
        test_cx.simulate_event(gpui::KeyDownEvent {
            keystroke: space.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        test_cx.simulate_event(gpui::KeyUpEvent { keystroke: space });
        let work_plan_expanded = test_cx.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .any(|snapshot| {
                    snapshot.label() == Some("Collapse work plan")
                        && snapshot.role() == Some(gpui::Role::Button)
                        && snapshot.focused() == Some(true)
                })
        });
        assert!(
            work_plan_expanded,
            "Space activates the semantic Work plan button"
        );
        let space = gpui::Keystroke::parse("space").expect("valid Space key");
        test_cx.simulate_event(gpui::KeyDownEvent {
            keystroke: space.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        test_cx.simulate_event(gpui::KeyUpEvent { keystroke: space });
        let work_plan_collapsed = test_cx.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .any(|snapshot| {
                    snapshot.label() == Some("Expand work plan")
                        && snapshot.role() == Some(gpui::Role::Button)
                        && snapshot.focused() == Some(true)
                })
        });
        assert!(
            work_plan_collapsed,
            "Space collapses Work plan without losing focus"
        );
        test_cx.update(gpui::Window::focus_next);
        let refresh_again = test_cx.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .any(|snapshot| {
                    snapshot.label() == Some("Refresh")
                        && snapshot.role() == Some(gpui::Role::Button)
                        && snapshot.focused() == Some(true)
                })
        });
        assert!(
            refresh_again,
            "forward traversal returns from Work plan to Refresh"
        );
        let mut composer_reached = false;
        for _ in 0..24 {
            test_cx.update(gpui::Window::focus_next);
            if test_cx.update(|window, _| editor_focus.is_focused(window)) {
                composer_reached = true;
                break;
            }
        }
        assert!(
            composer_reached,
            "Tab traversal from Refresh continues into the seat composer"
        );
        test_cx.simulate_keystrokes("shift-tab");
        let recovery_action_focus = test_cx.update(|window, cx| {
            window
                .focused(cx)
                .expect("Shift+Tab reaches the recovery action above the composer")
        });
        let recovery_control_focused = test_cx.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .any(|snapshot| {
                    snapshot.label() == Some("Refresh provider settings")
                        && snapshot.role() == Some(gpui::Role::Button)
                        && snapshot.focused() == Some(true)
                })
        });
        assert!(
            recovery_control_focused,
            "the recovery action remains a semantic focused button"
        );
        assert_ne!(
            recovery_action_focus, editor_focus,
            "Shift+Tab moves from the draft to the recovery action"
        );

        test_cx.simulate_keystrokes("tab");
        let reverse_editor_focus = test_cx.update(|window, cx| window.focused(cx).unwrap());
        assert_eq!(reverse_editor_focus, editor_focus);
        test_cx.update(|_, cx| {
            assert_eq!(
                view.read(cx).editor.read(cx).value().trim(),
                "hello",
                "Tab navigation never inserts indentation into the inline draft"
            );
        });

        let protected = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        assert_eq!(
            protected.seats[0].delivery.effective_guard,
            DeliveryGuardState::Protected,
            "the rendered takeover request immediately protects delivery"
        );
        let stop_bounds = test_cx
            .debug_bounds("seat-view-stop-run")
            .expect("an active seat run exposes its Stop control");
        test_cx.simulate_click(stop_bounds.center(), Modifiers::default());
        test_cx
            .condition(&view, |_, _| cancelled_streams.load(Ordering::SeqCst) == 1)
            .await;
        assert_eq!(
            cancelled_streams.load(Ordering::SeqCst),
            1,
            "Stop cancels the active provider stream"
        );
        assert!(tokio_runtime.block_on(initial_generate).unwrap().is_err());
        let stopped = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        assert!(matches!(
            stopped.seats[0].current_run,
            ViewAvailability::Available(None)
        ));
        assert!(matches!(
            &stopped.seats[0].current_task,
            ViewAvailability::Available(None)
        ));
        assert_eq!(
            store.task_execution_input(project, task).unwrap(),
            None,
            "the durable task still exists and this fixture has no pinned input artifact"
        );
        test_cx
            .condition(&view, |view, _| {
                view.control == ControlPresentation::ControlReady
            })
            .await;
        assert!(test_cx.update(|_, cx| view.read(cx).control_action_state().can_take_control));
        view.update_in(test_cx, |view, window, cx| {
            view.set_target(data.clone(), target, stopped.seats[0].clone(), window, cx);
        });
        test_cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = test_cx
            .debug_bounds("seat-control-action")
            .expect("a fresh takeover request is available after the run drains");
        test_cx.simulate_click(bounds.center(), Modifiers::default());
        test_cx
            .condition(&view, |view, _| {
                view.control == ControlPresentation::ControlReady
            })
            .await;
        test_cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = test_cx
            .debug_bounds("seat-control-action")
            .expect("the drained seat requests explicit takeover confirmation");
        test_cx.simulate_click(bounds.center(), Modifiers::default());
        test_cx
            .condition(&view, |view, _| {
                view.control == ControlPresentation::YouHaveControl
            })
            .await;

        let controlled = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        assert_eq!(
            controlled.seats[0].delivery.effective_guard,
            DeliveryGuardState::Protected
        );
        let ViewAvailability::Available(control_revision) =
            controlled.seats[0].delivery.control_revision
        else {
            panic!("control lease persists a control revision");
        };
        let held_execution = SeatMessageExecution {
            run: hull_core::RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            route: RouteId::from("seat-takeover-test-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("routes/takeover.toml").unwrap(),
                ContentHash::sha256(b"seat takeover fixture route"),
            ),
            max_output_tokens: Some(32),
        };
        let held_record = match tokio_runtime
            .block_on(runtime.deliver_seat_message(DeliverSeatMessageInput {
                command_id: CommandId::new(),
                delivery,
                project,
                seat: seat_id,
                expected_generation: None,
                expected_control_revision: control_revision,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "send after handback".into(),
                    }],
                ),
                execution: held_execution.clone(),
            }))
            .unwrap()
        {
            SeatMessageDelivery::Held { record, .. } => record,
            SeatMessageDelivery::Submitted { .. } => {
                panic!("message sent while the user controls the seat must be held")
            }
        };
        assert_eq!(held_record.id, delivery);
        assert_eq!(held_record.reason, HeldDeliveryReason::DeliveryPaused);
        assert_eq!(held_record.disposition, HeldDeliveryDisposition::Held);
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        let submit_command = CommandId::new();
        let submit = SubmitHeldDeliveryInput {
            command_id: submit_command,
            delivery: held_record.id,
            seat: seat_id,
            expected_delivery_revision: held_record.revision,
            expected_generation: None,
            expected_control_revision: control_revision,
            actor: Actor::User,
            run: hull_core::RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            route: RouteId::from("seat-takeover-test-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("routes/takeover.toml").unwrap(),
                ContentHash::sha256(b"seat takeover fixture route"),
            ),
            max_output_tokens: Some(32),
        };
        // The rejected pre-handback attempt is a separate command from the later explicit action.
        let blocked_submit = SubmitHeldDeliveryInput {
            command_id: CommandId::new(),
            ..submit.clone()
        };
        assert!(matches!(
            tokio_runtime.block_on(runtime.submit_held_delivery(blocked_submit)),
            Err(hull_runtime::RuntimeError::Store(
                hull_runtime::StoreError::ControlBlocked
            ))
        ));
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        assert!(matches!(
            store
                .held_delivery(project, seat_id, delivery)
                .unwrap()
                .disposition,
            HeldDeliveryDisposition::Held
        ));
        let held_message = HeldSeatMessage {
            delivery: submit.delivery,
            revision: submit.expected_delivery_revision,
            seat: submit.seat,
            expected_generation: submit.expected_generation,
            submit_command: submit.command_id,
            execution: SeatMessageExecution {
                run: submit.run,
                attempt: submit.attempt,
                task: submit.task,
                scope: submit.scope,
                route: submit.route.clone(),
                route_source: submit.route_source.clone(),
                max_output_tokens: submit.max_output_tokens,
            },
        };
        view.update_in(test_cx, |view, _, cx| {
            view.held_delivery = Some(held_message);
            view.held_delivery_review.items = vec![HeldDeliveryReview {
                record: (*held_record).clone(),
                text: Some("send after handback".to_owned()),
            }];
            cx.notify();
        });

        test_cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = test_cx
            .debug_bounds("seat-control-action")
            .expect("Hand back action is rendered");
        test_cx.simulate_click(bounds.center(), Modifiers::default());
        test_cx
            .condition(&view, |view, _| {
                view.control == ControlPresentation::Observing
            })
            .await;
        let after_handback = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        let ViewAvailability::Available(released_control_revision) =
            after_handback.seats[0].delivery.control_revision
        else {
            panic!("handback persists a control revision");
        };
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        assert!(matches!(
            store
                .held_delivery(project, seat_id, delivery)
                .unwrap()
                .disposition,
            HeldDeliveryDisposition::Held
        ));
        view.update_in(test_cx, |view, _, cx| {
            view.submit_held_delivery(delivery, held_record.revision, cx);
        });
        test_cx
            .condition(&view, |view, _| view.held_delivery.is_none())
            .await;
        test_cx.update(|_, cx| {
            let view = view.read(cx);
            assert!(
                view.composer_error.is_none(),
                "Send should succeed after handback: {:?}",
                view.composer_error
            );
            assert!(view.held_delivery.is_none());
        });
        tokio_runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(10), provider_started.notified()).await
            })
            .expect("explicit Send enters the provider stream within 10 seconds");
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        let released_submit = SubmitHeldDeliveryInput {
            expected_control_revision: released_control_revision,
            ..submit.clone()
        };
        let receipt = tokio_runtime
            .block_on(runtime.submit_held_delivery(released_submit.clone()))
            .unwrap();
        assert_eq!(receipt.command_id, submit_command);
        assert_eq!(
            tokio_runtime
                .block_on(runtime.submit_held_delivery(released_submit.clone()))
                .unwrap(),
            receipt,
            "replaying the same held message returns its original receipt"
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        assert!(matches!(
            store.held_delivery(project, seat_id, delivery).unwrap().disposition,
            HeldDeliveryDisposition::Submitted { new_command, .. } if new_command == submit_command
        ));

        tokio_runtime
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .unwrap();
        drop(view);
        drop(runtime);
        drop(store);
    }

    #[gpui::test]
    #[allow(clippy::too_many_lines)] // Covers typing, seat isolation, relaunch, and the failed history path together.
    async fn seat_composer_draft_survives_relaunch_when_transcript_history_fails(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        let directory = TempDir::new().unwrap();
        let runtime = Runtime::new(
            Store::open(directory.path().join("hull.sqlite")).unwrap(),
            directory.path().join("artifacts"),
            vec![],
            vec![],
        )
        .unwrap();
        let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let project = hull_core::ProjectId::new();
        let seat_id = hull_core::SeatId::new();
        let target = SeatViewTarget {
            project,
            seat: seat_id,
            epoch: 1,
        };
        let data = crate::shell::runtime_data::RuntimeProjectData::for_test_with_data_dir(
            runtime.clone(),
            tokio_runtime.handle().clone(),
            project,
            "Draft proof",
            directory.path().to_path_buf(),
        );
        let mut seat = seat_view_with_route(ViewAvailability::Available(None));
        seat.project = project;
        seat.seat = seat_id;
        // Enable the latest-run history lookup for the seat.
        seat.current_run = ViewAvailability::Available(None);
        let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let preferences_path = directory.path().join("preferences.json");
        assert!(!preferences_path.exists());
        // This local preview prefix persists through real typing without requesting seat control.
        let draft_text = "/context";

        let (first_view, first_window) = test_cx.add_window_view(|window, cx| {
            SeatView::new_with_draft_preferences_path(
                data.clone(),
                None,
                target,
                seat.clone(),
                &theme,
                preferences_path.clone(),
                window,
                cx,
            )
        });
        first_window.update(|window, cx| {
            first_view
                .read(cx)
                .editor
                .focus_handle(cx)
                .focus(window, cx);
        });
        first_window.simulate_input(draft_text);
        assert!(
            preferences_path.exists(),
            "typing the first draft creates preferences.json"
        );
        assert_eq!(
            crate::voice_preferences::load_seat_composer_draft(
                &preferences_path,
                Some(directory.path()),
                project,
                seat_id,
            )
            .unwrap()
            .as_deref(),
            Some(draft_text),
            "typing in the seat composer writes the existing preferences file"
        );
        assert_eq!(
            crate::voice_preferences::load_seat_composer_draft(
                &preferences_path,
                Some(directory.path()),
                project,
                hull_core::SeatId::new(),
            )
            .unwrap(),
            None,
            "drafts are isolated by seat"
        );

        assert_eq!(
            crate::voice_preferences::load_seat_composer_draft(
                &preferences_path,
                Some(directory.path()),
                hull_core::ProjectId::new(),
                seat_id,
            )
            .unwrap(),
            None,
            "drafts are isolated by project"
        );
        drop(first_view);
        tokio_runtime
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .unwrap();
        drop(tokio_runtime);
        // Dropping the test executor makes the reopened transcript page read fail predictably.
        let mut reopened_seat = seat.clone();
        reopened_seat.current_run = ViewAvailability::Available(Some(RunId::new()));
        let (reopened_view, reopened_window) = test_cx.add_window_view(|window, cx| {
            SeatView::new_with_draft_preferences_path(
                data.clone(),
                None,
                target,
                reopened_seat.clone(),
                &theme,
                preferences_path.clone(),
                window,
                cx,
            )
        });
        reopened_window
            .condition(&reopened_view, |view, cx| {
                crate::transcript::tests::has_load_error(view.transcript.read(cx))
            })
            .await;
        reopened_window.update(|_, cx| {
            let view = reopened_view.read(cx);
            assert_eq!(view.editor.read(cx).value(), draft_text);
            assert_eq!(view.control, ControlPresentation::Observing);
        });
    }

    #[gpui::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This verifies that scratch stores with shared IDs do not share composer drafts."
    )]
    fn seat_composer_drafts_do_not_cross_data_directories(test_cx: &mut gpui::TestAppContext) {
        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        let root = TempDir::new().unwrap();
        let first_data_dir = root.path().join("scratch-one");
        let second_data_dir = root.path().join("scratch-two");
        std::fs::create_dir_all(&first_data_dir).unwrap();
        std::fs::create_dir_all(&second_data_dir).unwrap();
        let first_runtime = Runtime::new(
            Store::open(first_data_dir.join("hull.sqlite")).unwrap(),
            first_data_dir.join("artifacts"),
            vec![],
            vec![],
        )
        .unwrap();
        let second_runtime = Runtime::new(
            Store::open(second_data_dir.join("hull.sqlite")).unwrap(),
            second_data_dir.join("artifacts"),
            vec![],
            vec![],
        )
        .unwrap();
        let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let project = hull_core::ProjectId::new();
        let seat_id = hull_core::SeatId::new();
        let target = SeatViewTarget {
            project,
            seat: seat_id,
            epoch: 1,
        };
        let first_data = crate::shell::runtime_data::RuntimeProjectData::for_test_with_data_dir(
            first_runtime.clone(),
            tokio_runtime.handle().clone(),
            project,
            "Scratch one",
            first_data_dir.clone(),
        );
        let second_data = crate::shell::runtime_data::RuntimeProjectData::for_test_with_data_dir(
            second_runtime.clone(),
            tokio_runtime.handle().clone(),
            project,
            "Scratch two",
            second_data_dir.clone(),
        );
        let mut seat = seat_view_with_route(ViewAvailability::Available(None));
        seat.project = project;
        seat.seat = seat_id;
        let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let preferences_path = root.path().join("shared-preferences/preferences.json");
        let draft_text = "only in scratch one";

        let (first_view, first_window) = test_cx.add_window_view(|window, cx| {
            SeatView::new_with_draft_preferences_path(
                first_data.clone(),
                None,
                target,
                seat.clone(),
                &theme,
                preferences_path.clone(),
                window,
                cx,
            )
        });
        first_window.simulate_input(draft_text);
        assert_eq!(
            crate::voice_preferences::load_seat_composer_draft(
                &preferences_path,
                Some(&first_data_dir),
                project,
                seat_id,
            )
            .unwrap()
            .as_deref(),
            Some(draft_text)
        );
        assert_eq!(
            crate::voice_preferences::load_seat_composer_draft(
                &preferences_path,
                Some(&second_data_dir),
                project,
                seat_id,
            )
            .unwrap(),
            None,
            "the same project and seat IDs in a separate data directory have no saved draft"
        );

        let (second_view, second_window) = test_cx.add_window_view(|window, cx| {
            SeatView::new_with_draft_preferences_path(
                second_data.clone(),
                None,
                target,
                seat.clone(),
                &theme,
                preferences_path.clone(),
                window,
                cx,
            )
        });
        second_window.update(|_, cx| {
            assert_eq!(second_view.read(cx).editor.read(cx).value(), "");
        });

        drop(first_view);
        drop(second_view);
        tokio_runtime
            .block_on(first_runtime.shutdown(ShutdownMode::Drain))
            .unwrap();
        tokio_runtime
            .block_on(second_runtime.shutdown(ShutdownMode::Drain))
            .unwrap();
    }

    fn seat_view_with_route(route: ViewAvailability<Option<String>>) -> RuntimeSeatView {
        use hull_core::{
            DeliveryGuardState, DeliveryPolicy, ExecutionState, LastActivity, QuiescenceState,
            SeatAttention, SeatDeliveryControl, SeatLifecycleState,
        };
        RuntimeSeatView {
            project: hull_core::ProjectId::new(),
            seat: hull_core::SeatId::new(),
            pod: ViewAvailability::Unknown,
            generation: ViewAvailability::Unknown,
            display_name: "Seat".into(),
            lifecycle: ViewAvailability::Available(SeatLifecycleState::Awake),
            attention: SeatAttention::None,
            current_task: ViewAvailability::Available(None),
            current_run: ViewAvailability::Available(None),
            route_label: route,
            last_activity: LastActivity::Unknown,
            usage: ViewAvailability::Unknown,
            delivery: SeatDeliveryControl {
                desired_policy: ViewAvailability::Available(DeliveryPolicy::Automatic),
                effective_guard: DeliveryGuardState::Unknown,
                execution: ExecutionState::Unknown,
                quiescence: QuiescenceState::Unknown,
                control_revision: ViewAvailability::Unknown,
                held_delivery_count: ViewAvailability::Unknown,
                reason: None,
            },
        }
    }
}
