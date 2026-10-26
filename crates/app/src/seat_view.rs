//! Composed seat detail surface, independent of shell navigation.

use std::{rc::Rc, time::Duration};

use gpui::{
    ClipboardItem, Context, Entity, FocusHandle, Focusable, Render, Subscription, Task, Window,
    div, prelude::*, px,
};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, TextareaState},
    menu::{DropdownMenu, PopupMenuItem},
};
use hull_core::{
    CommandId, ControlHolderId, SeatUsage, SeatView as RuntimeSeatView, UsageCoverage,
    ViewAvailability,
};
use hull_runtime::ControlLease;

use crate::{
    composer_pill::{
        ComposerFocusMode, ComposerPill, ComposerPillFocusHandles, ComposerPillHandlers,
        ComposerPillProps,
    },
    shell::runtime_data::{ProjectSelection, RuntimeProjectData},
    theme::{META_SIZE, TITLE_SIZE, Theme, spacing},
};

const CONTROL_REFRESH_INTERVAL: Duration = Duration::from_millis(100);
const CONTROL_CHIP_WIDTH: f32 = 156.;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SeatViewTarget {
    pub project: hull_core::ProjectId,
    pub seat: hull_core::SeatId,
    pub epoch: u64,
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

struct ControlSendFeedback {
    disabled_reason: Option<String>,
    inline_notice: Option<String>,
}

fn control_send_feedback(
    control: ControlPresentation,
    is_active_task: bool,
    seat_name: &str,
) -> ControlSendFeedback {
    let inline_notice = (control == ControlPresentation::TakingControl && is_active_task)
        .then(|| pending_control_send_message(seat_name));
    let disabled_reason =
        (is_active_task && control != ControlPresentation::YouHaveControl).then(|| {
            inline_notice.clone().unwrap_or_else(|| match control {
                ControlPresentation::Blocked => "Control is protected".to_owned(),
                _ => "Type a message to request control".to_owned(),
            })
        });
    ControlSendFeedback {
        disabled_reason,
        inline_notice,
    }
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
    target: SeatViewTarget,
    seat: RuntimeSeatView,
    undo_menu_focus: FocusHandle,
    control: ControlPresentation,
    control_request: Option<PendingControlRequest>,
    control_lease: Option<ControlLease>,
    handback_command: Option<CommandId>,
    control_task: Option<Task<()>>,
    message_task: Option<Task<()>>,
    transcript: Entity<crate::transcript::TranscriptView>,
    todo_view: Entity<crate::seat_todo_view::SeatTodoView>,
    editor: Entity<TextareaState>,
    _editor_subscription: Subscription,
    schedule_focus: FocusHandle,
    composer_focus_handles: ComposerPillFocusHandles,
    window_handle: gpui::AnyWindowHandle,
    composer_sending: bool,
    composer_error: Option<String>,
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
            &handles.voice,
            &handles.send,
        ]
        .into_iter()
        .any(|focus| focus.is_focused(window))
    }

    fn control_action(&self, cx: &Context<Self>) -> Option<Button> {
        match self.control {
            ControlPresentation::YouHaveControl => Some(
                Button::new("seat-control-action")
                    .accessibility_id("seat-control-action")
                    .debug_selector(|| "seat-control-action".into())
                    .label("Hand back")
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| this.hand_back(cx))),
            ),
            ControlPresentation::ControlReady => Some(
                Button::new("seat-control-action")
                    .accessibility_id("seat-control-action")
                    .debug_selector(|| "seat-control-action".into())
                    .label("Take control")
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| this.take_control(cx))),
            ),
            ControlPresentation::Blocked => Some(
                Button::new("seat-control-action")
                    .accessibility_id("seat-control-action")
                    .debug_selector(|| "seat-control-action".into())
                    .label("Retry")
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| this.take_control(cx))),
            ),
            ControlPresentation::HandingBack => Some(
                Button::new("seat-control-action")
                    .accessibility_id("seat-control-action")
                    .debug_selector(|| "seat-control-action".into())
                    .label("Hand back")
                    .small()
                    .primary()
                    .disabled(true),
            ),
            ControlPresentation::Observing | ControlPresentation::TakingControl => None,
        }
    }

    fn render_seat_overflow(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let seat_id = self.target.seat.to_string();
        let undo_enabled = self.transcript.read(cx).undo_menu_item_enabled();
        let undo = Rc::new(cx.listener(|this, _, window, cx| {
            this.request_undo_file_changes(window, cx);
        }));
        let overflow = Button::new("seat-overflow")
            .accessibility_id("seat-overflow")
            .accessibility_label("Seat actions")
            .icon(IconName::Ellipsis)
            .small()
            .ghost()
            .tooltip("Seat actions")
            .dropdown_menu(move |menu, _, _| {
                menu.item(
                    PopupMenuItem::new("Undo file changes")
                        .disabled(!undo_enabled)
                        .on_click({
                            let undo = Rc::clone(&undo);
                            move |event, window, app| undo(event, window, app)
                        }),
                )
                .item(PopupMenuItem::new("Copy seat ID").on_click({
                    let seat_id = seat_id.clone();
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(seat_id.clone()));
                    }
                }))
            });
        crate::theme::focus_ring(
            div().child(overflow),
            &self.undo_menu_focus,
            window,
            &self.theme,
        )
    }

    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.task_title().to_owned();
        let metadata = [
            Some(self.seat.display_name.clone()),
            Some(self.data.project_name().to_owned()),
            self.model_label().map(str::to_owned),
            self.cost_label(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let status = match self.control {
            ControlPresentation::Observing | ControlPresentation::ControlReady => div()
                .w(px(CONTROL_CHIP_WIDTH))
                .flex()
                .justify_center()
                .child(crate::components::status_chip(
                    crate::fixtures::app_seat_status_for_view(&self.seat),
                    format!("seat-view-status-{}", self.target.seat),
                    &self.theme,
                ))
                .into_any_element(),
            ControlPresentation::TakingControl => self.control_status("Taking control"),
            ControlPresentation::YouHaveControl => self.control_status("You have control"),
            ControlPresentation::HandingBack => self.control_status("Handing back"),
            ControlPresentation::Blocked => self.control_status("Control protected"),
        };
        let action = self.control_action(cx);
        let overflow = self.render_seat_overflow(window, cx);

        div()
            .w_full()
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .border_b_1()
            .border_color(self.theme.border)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(TITLE_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(self.theme.text)
                            .child(title),
                    )
                    .child(status)
                    .when_some(action, gpui::ParentElement::child)
                    .child(overflow),
            )
            .child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.text_muted)
                    .child(metadata),
            )
    }

    fn control_status(&self, label: &'static str) -> gpui::AnyElement {
        let (status, label, description, accent) = match self.control {
            ControlPresentation::TakingControl => (
                crate::fixtures::AppSeatStatus::Unknown,
                "Taking control",
                "Control request is in progress.",
                false,
            ),
            ControlPresentation::YouHaveControl => (
                crate::fixtures::AppSeatStatus::Human,
                "You have control",
                "You have control of this seat.",
                true,
            ),
            ControlPresentation::HandingBack => (
                crate::fixtures::AppSeatStatus::Human,
                "Handing back",
                "Control is being handed back to the seat.",
                false,
            ),
            ControlPresentation::Blocked => (
                crate::fixtures::AppSeatStatus::Waiting,
                "Control protected",
                "Control could not be acquired. Protected input is unavailable.",
                false,
            ),
            ControlPresentation::Observing | ControlPresentation::ControlReady => (
                crate::fixtures::AppSeatStatus::Unknown,
                label,
                "Seat status is unavailable.",
                false,
            ),
        };
        crate::components::status_chip_with_label(
            status,
            label,
            description,
            format!("seat-view-status-{}", self.target.seat),
            &self.theme,
            accent,
        )
        .into_any_element()
    }

    pub(crate) fn request_undo_file_changes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.transcript.update(cx, |transcript, cx| {
            transcript.request_undo_file_changes(window, cx);
        });
    }

    pub(crate) fn request_undo_file_changes_for(
        &mut self,
        project: hull_core::ProjectId,
        seat: hull_core::SeatId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.target.project != project || self.target.seat != seat {
            return false;
        }
        self.request_undo_file_changes(window, cx);
        true
    }

    pub(crate) fn control_action_state(&self) -> ControlActionState {
        ControlActionState {
            presentation: self.control,
            can_take_control: match self.control {
                ControlPresentation::Observing => self.control_request_input().is_some(),
                ControlPresentation::ControlReady | ControlPresentation::Blocked => {
                    self.control_request.is_some()
                }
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

    pub(crate) fn new(
        data: RuntimeProjectData,
        target: SeatViewTarget,
        seat: RuntimeSeatView,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let transcript_data = data.clone();
        let transcript_seat = seat.clone();
        let undo_menu_focus = cx.focus_handle().tab_stop(true);
        let undo_button_focus = cx.focus_handle().tab_stop(true);
        let transcript = cx.new(|cx| {
            crate::transcript::TranscriptView::new(
                transcript_data,
                target,
                transcript_seat,
                undo_button_focus,
                window,
                cx,
            )
        });
        let todo_view =
            cx.new(|cx| crate::seat_todo_view::SeatTodoView::new(data.clone(), target, theme, cx));
        let editor = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(format!("Message {}…", seat.display_name))
        });
        let window_handle = window.window_handle();
        let editor_for_events = editor.clone();
        let editor_subscription = cx.subscribe(&editor, move |view, _, event, cx| match event {
            InputEvent::Change => {
                view.composer_error = None;
                let has_text = !editor_for_events.read(cx).value().trim().is_empty();
                if has_text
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
        Self {
            data,
            target,
            seat,
            undo_menu_focus,
            control: ControlPresentation::Observing,
            control_request: None,
            control_lease: None,
            handback_command: None,
            control_task: None,
            message_task: None,
            transcript,
            todo_view,
            editor,
            _editor_subscription: editor_subscription,
            schedule_focus: composer_focus,
            composer_focus_handles: ComposerPillFocusHandles {
                project: cx.focus_handle(),
                seat: cx.focus_handle(),
                voice: cx.focus_handle(),
                send: cx.focus_handle(),
            },
            window_handle,
            composer_sending: false,
            composer_error: None,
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
        self.todo_view.update(cx, |todo_view, cx| {
            todo_view.set_target(data.clone(), target, cx);
        });
        if self.target != target {
            self.target = target;
            self.control = ControlPresentation::Observing;
            self.control_request = None;
            self.control_lease = None;
            self.handback_command = None;
            self.control_task = None;
            self.message_task = None;
            self.editor.update(cx, |editor, editor_cx| {
                editor.set_value(String::new(), window, editor_cx);
            });
            self.composer_error = None;
        }
        self.data = data;
        self.seat = seat;
        self.refresh_control_presentation();
        cx.notify();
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
        cx: &mut Context<Self>,
    ) {
        if started.project != self.target.project || started.owner != self.target.seat {
            return;
        }
        self.transcript.update(cx, |transcript, cx| {
            transcript.attach_started_run(started, cx);
        });
        cx.notify();
    }

    pub(crate) fn set_theme(&mut self, theme: &Theme, cx: &mut Context<Self>) {
        self.theme = *theme;
        self.todo_view.update(cx, |todo_view, cx| {
            todo_view.set_theme(theme, cx);
        });
        cx.notify();
    }

    pub(crate) fn take_control(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.control_request {
            if let Some(request_id) = pending.request_id {
                self.acquire_control(request_id, pending.acquire_command, pending.input, cx);
            } else {
                self.send_control_request(pending, cx);
            }
            return;
        }
        let Some(request) = self.control_request_input() else {
            self.control = ControlPresentation::Blocked;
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
        self.control_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .request_seat_control(pending.command, pending.input)
                .await;
            let should_watch_drain = this.update(cx, |this, cx| {
                if this.target != target {
                    return false;
                }
                let Ok(request_id) = result else {
                    this.control = ControlPresentation::Blocked;
                    cx.notify();
                    return false;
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
            loop {
                cx.background_executor()
                    .timer(CONTROL_REFRESH_INTERVAL)
                    .await;
                let outcome = data
                    .load_project(ProjectSelection::new(target.project, CommandId::new()))
                    .await;
                let seat = match outcome.result {
                    Ok(snapshot) => snapshot
                        .seats
                        .into_iter()
                        .find(|seat| seat.seat == target.seat),
                    Err(_) => continue,
                };
                let Some(seat) = seat else {
                    let _ = this.update(cx, |this, cx| {
                        if this.target == target {
                            this.control = ControlPresentation::Blocked;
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
                        this.seat = seat;
                        this.refresh_control_presentation();
                        if this.control != previous {
                            cx.notify();
                        }
                        this.control == ControlPresentation::TakingControl
                    })
                    .unwrap_or(false);
                if !keep_watching {
                    break;
                }
            }
        }));
    }

    pub(crate) fn hand_back(&mut self, cx: &mut Context<Self>) {
        let Some(lease) = self.control_lease.take() else {
            return;
        };
        let data = self.data.clone();
        let target = self.target;
        self.control = ControlPresentation::HandingBack;
        let command = self.handback_command.unwrap_or_else(CommandId::new);
        self.handback_command = Some(command);
        self.control_task = Some(cx.spawn(async move |this, cx| {
            let result = data.handback_seat_control(command, lease.clone()).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                if result.is_ok() {
                    this.control_lease = None;
                    this.control_request = None;
                    this.handback_command = None;
                    this.control = ControlPresentation::Observing;
                } else {
                    this.control_lease = Some(lease);
                    this.control = ControlPresentation::YouHaveControl;
                }
                cx.notify();
            });
        }));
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
                    Err(_) => this.control = ControlPresentation::Blocked,
                }
                cx.notify();
            });
        }));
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
        let message = self.editor.read(cx).value().trim().to_owned();
        if message.is_empty() || self.composer_sending {
            return;
        }
        if matches!(self.seat.current_task, ViewAvailability::Available(Some(_)))
            && self.control != ControlPresentation::YouHaveControl
        {
            return;
        }
        self.composer_sending = true;
        self.composer_error = None;
        let data = self.data.clone();
        let seat = self.seat.clone();
        let target = self.target;
        self.message_task = Some(cx.spawn(async move |this, cx| {
            let result = data.send_seat_message(seat, message).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                this.composer_sending = false;
                match result {
                    Ok(crate::shell::runtime_data::SeatMessageResult::Started(started)) => {
                        let editor = this.editor.clone();
                        let window_handle = this.window_handle;
                        let _ = window_handle.update(cx, |_, window, cx| {
                            editor.update(cx, |editor, editor_cx| {
                                editor.set_value(String::new(), window, editor_cx);
                            });
                        });
                        this.attach_started_run(started, cx);
                    }
                    Ok(crate::shell::runtime_data::SeatMessageResult::Held) => {
                        let editor = this.editor.clone();
                        let window_handle = this.window_handle;
                        let _ = window_handle.update(cx, |_, window, cx| {
                            editor.update(cx, |editor, editor_cx| {
                                editor.set_value(String::new(), window, editor_cx);
                            });
                        });
                        this.composer_error =
                            Some("Message saved and waiting for delivery to resume.".to_owned());
                    }
                    Err(error) => this.composer_error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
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

impl Render for SeatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_active_task = matches!(
            &self.seat.current_task,
            ViewAvailability::Available(Some(_))
        );
        let feedback = control_send_feedback(self.control, is_active_task, &self.seat.display_name);
        let composer = ComposerPill::new(ComposerPillProps {
            id_prefix: "seat-chat".to_owned(),
            editor: self.editor.clone(),
            input_label: format!("Message {}", self.seat.display_name),
            send_label: "Send message".to_owned(),
            empty_send_label: "Send message unavailable: Write a message".to_owned(),
            max_width: 720.,
            show_schedule: false,
            project: self.data.project_name().to_owned(),
            seat: self.seat.display_name.clone(),
            model: self.model_label().unwrap_or("Model unavailable").to_owned(),
            error: feedback
                .inline_notice
                .or_else(|| self.composer_error.clone()),
            send_disabled_reason: feedback.disabled_reason,
            progress: None,
            sending: self.composer_sending,
            model_picker_enabled: false,
            theme: self.theme,
            schedule_focus: self.schedule_focus.clone(),
            focus_handles: self.composer_focus_handles.clone(),
            focus_mode: ComposerFocusMode::Inline,
        })
        .handlers(ComposerPillHandlers {
            send: Some(std::rc::Rc::new(cx.listener(|this, _, window, cx| {
                let _ = window;
                this.send_message(cx);
            }))),
            ..Default::default()
        });
        let held_count = match self.seat.delivery.held_delivery_count {
            ViewAvailability::Available(count) if count > 0 => Some(count),
            _ => None,
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(self.theme.bg)
            .child(self.render_header(window, cx))
            .child(self.todo_view.clone())
            .child(self.transcript.clone())
            .when_some(held_count, |this, count| {
                this.child(
                    div()
                        .px(px(spacing::MD))
                        .py(px(spacing::XS))
                        .text_size(px(META_SIZE))
                        .text_color(self.theme.text_muted)
                        .child(format!(
                            "Automatic messages wait while you have control · {count} {} waiting",
                            if count == 1 { "message" } else { "messages" }
                        )),
                )
            })
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .child(composer),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use gpui::Modifiers;
    use hull_core::{
        Actor, AttemptId, ContentBlock, ContentHash, DeliveryGuardState, DeliveryPolicy,
        HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryReason, Message, MessageId,
        ProjectRelativePath, QueueItemId, Role, Scope, SourceRevision, ViewAvailability,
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
        after: FocusHandle,
    }

    impl Render for SeatViewFocusHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.view.clone())
                .child(
                    div()
                        .id("after-seat-chat")
                        .track_focus(&self.after)
                        .tab_stop(true)
                        .child("Next page control"),
                )
        }
    }

    #[test]
    fn pending_control_feedback_shows_the_same_message_inline_and_on_send() {
        let feedback = control_send_feedback(ControlPresentation::TakingControl, true, "Builder");
        let expected = "Builder is finishing its turn. Send again once you have control.";
        assert_eq!(feedback.inline_notice.as_deref(), Some(expected));
        assert_eq!(feedback.disabled_reason.as_deref(), Some(expected));

        let in_control =
            control_send_feedback(ControlPresentation::YouHaveControl, true, "Builder");
        assert!(in_control.inline_notice.is_none());
        assert!(in_control.disabled_reason.is_none());
    }

    struct GatedSeatProvider {
        started: Arc<Notify>,
        release: Arc<Notify>,
        calls: Arc<AtomicUsize>,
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
            Box::pin(async move {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    started.notify_one();
                    Ok(Box::pin(stream::once(async move {
                        release.notified().await;
                        Ok(ProviderEvent::Completed)
                    })) as ProviderStream)
                } else {
                    Ok(Box::pin(stream::iter(vec![
                        Ok(ProviderEvent::TextDelta("held input accepted".into())),
                        Ok(ProviderEvent::Completed),
                    ])) as ProviderStream)
                }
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
                tokio::time::timeout(Duration::from_secs(3), provider_started.notified()).await
            })
            .expect("fake provider entered its active stream");

        let snapshot = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        let seat = snapshot.seats[0].clone();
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
        let after_focus_slot = Rc::new(RefCell::new(None));
        let after_slot = after_focus_slot.clone();
        let (_root, test_cx) = test_cx.add_window_view(|window, cx| {
            let view =
                cx.new(|cx| SeatView::new(data.clone(), target, seat.clone(), &theme, window, cx));
            *slot.borrow_mut() = Some(view.clone());
            let after = cx.focus_handle().tab_stop(true);
            *after_slot.borrow_mut() = Some(after.clone());
            SeatViewFocusHarness { view, after }
        });
        let view = seat_view_slot
            .borrow()
            .clone()
            .expect("seat view was created with the focus harness");
        test_cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(test_cx, |view, _, cx| view.take_control(cx));
        test_cx
            .condition(&view, |view, _| {
                view.control_request
                    .is_some_and(|request| request.request_id.is_some())
            })
            .await;

        view.update_in(test_cx, |view, window, cx| {
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("Keep this draft", window, editor_cx);
            });
        });
        view.update_in(test_cx, |view, window, cx| {
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
        test_cx.simulate_keystrokes("enter");
        test_cx.update(|_, cx| {
            let draft = view.read(cx).editor.read(cx).value();
            assert_eq!(
                draft.trim(),
                "Keep this draft",
                "pending-control Enter keeps the draft content and newline semantics"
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
        let after_focus = after_focus_slot
            .borrow()
            .clone()
            .expect("the following page focus target was created");
        test_cx.simulate_keystrokes("tab");
        let next_page_focus = test_cx.update(|window, cx| {
            window
                .focused(cx)
                .expect("Tab advances past controls without actions")
        });
        assert_eq!(next_page_focus, after_focus);
        test_cx.update(gpui::Window::focus_prev);
        let reverse_editor_focus = test_cx.update(|window, cx| window.focused(cx).unwrap());
        assert_eq!(reverse_editor_focus, editor_focus);
        test_cx.update(|_, cx| {
            assert_eq!(
                view.read(cx).editor.read(cx).value().trim(),
                "Keep this draft",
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
        provider_release.notify_one();
        tokio_runtime.block_on(initial_generate).unwrap().unwrap();
        let quiescent = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        assert!(matches!(
            quiescent.seats[0].current_run,
            ViewAvailability::Available(None)
        ));
        test_cx
            .condition(&view, |view, _| {
                view.control == ControlPresentation::ControlReady
            })
            .await;
        view.update_in(test_cx, |view, window, cx| {
            view.set_target(data.clone(), target, quiescent.seats[0].clone(), window, cx);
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

        view.update_in(test_cx, |view, window, cx| {
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
        test_cx.update(|window, cx| window.draw(cx).clear(cx));
        test_cx.simulate_keystrokes("tab");
        let enabled_send_focus = test_cx.update(|window, cx| window.focused(cx).unwrap());
        let send_focus = test_cx.update(|_, cx| view.read(cx).composer_focus_handles.send.clone());
        assert_eq!(enabled_send_focus, send_focus);
        test_cx.simulate_keystrokes("tab");
        let after_enabled_send = test_cx.update(|window, cx| window.focused(cx).unwrap());
        assert_eq!(after_enabled_send, after_focus);
        // The Seats detail path in AppShell delegates page-boundary reverse traversal to
        // Window::focus_prev. Start from the following rendered page stop, not a composer
        // control, so this checks that GPUI's real tab map includes the enabled Send action.
        test_cx.update(gpui::Window::focus_prev);
        let reverse_page_entry_focus = test_cx.update(|window, cx| window.focused(cx).unwrap());
        assert_eq!(
            reverse_page_entry_focus, send_focus,
            "Shift+Tab from the following page stop enters at the last enabled composer action"
        );
        test_cx.simulate_keystrokes("shift-tab");
        let reverse_enabled_editor = test_cx.update(|window, cx| window.focused(cx).unwrap());
        assert_eq!(reverse_enabled_editor, editor_focus);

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
                execution: SeatMessageExecution {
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
                },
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
        assert!(matches!(
            tokio_runtime.block_on(runtime.submit_held_delivery(submit.clone())),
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
        let released_submit = SubmitHeldDeliveryInput {
            expected_control_revision: released_control_revision,
            ..submit.clone()
        };
        let receipt = tokio_runtime
            .block_on(runtime.submit_held_delivery(released_submit.clone()))
            .unwrap();
        assert_eq!(receipt.command_id, submit_command);
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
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

    #[test]
    fn unknown_model_and_cost_are_omitted() {
        assert_eq!(
            model_label(&seat_view_with_route(ViewAvailability::Unknown)),
            None
        );
        assert_eq!(cost_label(&ViewAvailability::Unknown), None);
        assert_eq!(cost_label(&usage_with_cost(UsageCoverage::Unknown)), None);
    }

    #[test]
    fn partial_cost_is_labeled_as_a_lower_bound() {
        let usage = usage_with_cost(UsageCoverage::Partial);
        assert_eq!(cost_label(&usage).as_deref(), Some("At least USD 1.250000"));
    }

    fn usage_with_cost(coverage: UsageCoverage) -> ViewAvailability<SeatUsage> {
        ViewAvailability::Available(SeatUsage {
            status: hull_core::UsageStatus::ProviderReported,
            token_coverage: UsageCoverage::Unknown,
            tokens: None,
            cost_coverage: coverage,
            costs: vec![hull_core::CostAmount {
                micros: 1_250_000,
                currency: hull_core::CurrencyCode::new("USD").unwrap(),
            }],
            catalog_revisions: Vec::new(),
        })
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
