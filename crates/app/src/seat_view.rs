//! Composed seat detail surface, independent of shell navigation.

mod control;
mod presentation;
mod provider_recovery;
mod send;
mod voice;

use std::{path::PathBuf, time::Duration};

use crate::voice_capture::VoiceHost;

use gpui::{Context, Entity, FocusHandle, Focusable, Subscription, Task, Window, prelude::*};
use gpui_component::input::{InputEvent, TextareaState};
use hull_core::{CommandId, RunId, RunState, SeatView as RuntimeSeatView, ViewAvailability};
use hull_runtime::ControlLease;

use crate::{
    composer_pill::{ComposerPillFocusHandles, Listener},
    shell::runtime_data::RuntimeProjectData,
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
        let todo_stale = matches!(
            crate::fixtures::app_seat_status_for_view(&seat),
            crate::fixtures::AppSeatStatus::Stale
        );
        let todo_view = cx.new(|cx| {
            let mut view =
                crate::seat_todo_view::SeatTodoView::new(data.clone(), target, theme, cx);
            view.set_stale(todo_stale, cx);
            view
        });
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
        Self {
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
        }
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
        let todo_stale = matches!(
            crate::fixtures::app_seat_status_for_view(&seat),
            crate::fixtures::AppSeatStatus::Stale
        );
        self.todo_view.update(cx, |todo_view, cx| {
            todo_view.set_target(data.clone(), target, cx);
            todo_view.set_stale(todo_stale, cx);
        });
        let target_changed = self.target != target;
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
}

#[cfg(test)]
mod tests;
