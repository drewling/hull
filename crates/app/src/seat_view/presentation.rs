use std::rc::Rc;

use gpui::{ClipboardItem, Context, Focusable, Render, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
};
use hull_core::{SeatUsage, UsageCoverage, ViewAvailability};

#[cfg(target_os = "macos")]
use crate::composer_pill::Listener;
use crate::{
    composer_pill::{
        ComposerFocusMode, ComposerPill, ComposerPillHandlers, ComposerPillProps,
        ComposerRecoveryAction, ComposerRecoveryNotice,
    },
    theme::{CHAT_COLUMN_MAX_WIDTH, COMPOSER_INPUT_SIZE, META_SIZE, TITLE_SIZE, spacing},
};

use super::{ControlPresentation, RuntimeSeatView, SeatView, control_send_feedback};
use crate::voice_capture::VoiceHost;

fn header_role(role: &str) -> String {
    if role.eq_ignore_ascii_case("operator") || role.eq_ignore_ascii_case("lead") {
        return "Project lead".to_owned();
    }
    let mut characters = role.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}

fn composer_error(
    control_error: Option<String>,
    inline_notice: Option<String>,
    composer_error: Option<String>,
    stop_error: Option<String>,
    model_error: Option<String>,
) -> Option<String> {
    control_error
        .or(inline_notice)
        .or(composer_error)
        .or(stop_error)
        .or(model_error)
}

impl SeatView {
    pub(crate) fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn stop_action(&self, cx: &Context<Self>) -> Option<Button> {
        let run = self.active_run()?;
        let target = self.target;
        let stopping = self.stop_requested_for == Some((self.target, run));
        Some(
            Button::new("seat-view-stop-run")
                .accessibility_id("seat-view-stop-run")
                .debug_selector(|| "seat-view-stop-run".to_owned())
                .icon(IconName::Square)
                .label(if stopping { "Stopping…" } else { "Stop" })
                .accessibility_label("Stop current seat turn")
                .tooltip(if stopping {
                    "Waiting for the turn to stop"
                } else {
                    "Stop this turn (Esc)"
                })
                .small()
                .ghost()
                .disabled(stopping)
                .on_click(cx.listener(move |this, _, _, cx| this.stop_run(target, run, cx))),
        )
    }

    fn composer_handlers(cx: &mut Context<Self>) -> ComposerPillHandlers {
        #[cfg(target_os = "macos")]
        let voice_hold_press: Option<Listener> = crate::voice_capture::hold_to_talk_enabled(cx)
            .then(|| {
                std::rc::Rc::new(cx.listener(|this: &mut Self, _, _, cx| this.hold_press(cx)))
                    as Listener
            });
        ComposerPillHandlers {
            model_choice: Some(std::rc::Rc::new(cx.listener(
                |this, target: &hull_core::SeatModelTarget, _, cx| {
                    this.model_picker
                        .update(cx, |picker, cx| picker.select(target.clone(), cx));
                },
            ))),
            model_menu_open: Some(std::rc::Rc::new(cx.listener(|this, open: &bool, _, cx| {
                this.model_picker
                    .update(cx, |picker, cx| picker.set_open(*open, cx));
            }))),
            #[cfg(target_os = "macos")]
            voice_hold_press,
            #[cfg(target_os = "macos")]
            voice_hold_release: Some(std::rc::Rc::new(
                cx.listener(|this, _, _, cx| this.hold_button_release(cx)),
            )),
            send: Some(std::rc::Rc::new(
                cx.listener(|this, _, _, cx| this.send_message(cx)),
            )),
            ..ComposerPillHandlers::default()
        }
    }

    fn voice_composer_handlers(cx: &mut Context<Self>) -> ComposerPillHandlers {
        ComposerPillHandlers {
            voice_record: Some(Rc::new(cx.listener(|this, _, _, cx| {
                this.begin_voice_capture(cx);
            }))),
            voice_stop: Some(Rc::new(cx.listener(|this, _, _, cx| {
                this.stop_voice_capture(cx);
            }))),
            voice_cancel: Some(Rc::new(cx.listener(|this, _, _, cx| {
                this.cancel_voice_capture(cx);
            }))),
            voice_discard: Some(Rc::new(cx.listener(|this, _, window, cx| {
                this.discard_voice_draft(window, cx);
            }))),
            capture_key_down: Some(Rc::new(cx.listener(|this, event, window, cx| {
                this.handle_voice_key_down(event, window, cx);
            }))),
            ..Self::composer_handlers(cx)
        }
    }

    fn sync_recovery_focus(
        &mut self,
        notice: Option<&ComposerRecoveryNotice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count =
            usize::from(notice.is_some_and(|notice| !notice.busy && !notice.actions.is_empty()));
        self.composer_focus_handles.recovery_actions = (0..count)
            .map(|index| {
                window
                    .use_keyed_state(format!("seat-chat.recovery-action-{index}"), cx, |_, cx| {
                        cx.focus_handle()
                    })
                    .read(cx)
                    .clone()
            })
            .collect();
    }

    fn render_seat_overflow(&self, window: &Window) -> impl IntoElement {
        let seat_id = self.target.seat.to_string();
        let overflow = Button::new("seat-overflow")
            .accessibility_id("seat-overflow")
            .accessibility_label("Seat actions")
            .icon(IconName::Ellipsis)
            .small()
            .ghost()
            .tooltip("Seat actions")
            .dropdown_menu(move |menu, _, _| {
                menu.item(PopupMenuItem::new("Copy seat ID").on_click({
                    let seat_id = seat_id.clone();
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(seat_id.clone()));
                    }
                }))
            });
        crate::theme::focus_ring(
            div().child(overflow),
            &self.overflow_focus,
            window,
            &self.theme,
        )
    }

    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.task_title().to_owned();
        let metadata = [
            self.role.as_deref().map(header_role),
            self.model_label().map(str::to_owned),
            self.cost_label(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let seat_status = crate::fixtures::app_seat_status_for_view(&self.seat);
        let status = match self.control {
            ControlPresentation::Observing | ControlPresentation::ControlReady => {
                let chip = crate::components::status_chip(
                    seat_status,
                    format!("seat-view-status-{}", self.target.seat),
                    &self.theme,
                );
                div().flex().justify_center().child(chip).into_any_element()
            }
            ControlPresentation::TakingControl => self.control_status("Taking control"),
            ControlPresentation::YouHaveControl => self.control_status("You have control"),
            ControlPresentation::HandingBack => self.control_status("Handing back"),
            ControlPresentation::Blocked => self.control_status("Control protected"),
        };
        let stop_action = self.stop_action(cx);
        let action = self.control_action(cx);
        let overflow = self.render_seat_overflow(window);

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
                    .when_some(stop_action, gpui::ParentElement::child)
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

    fn control_status(&self, fallback_label: &'static str) -> gpui::AnyElement {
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
                fallback_label,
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
}

impl SeatView {
    pub(crate) fn handle_voice_key_up(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        crate::voice_capture::is_dictate_key_release(key) && self.dictate_key_up(cx)
    }

    fn handle_voice_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dictate_key_down(event, window, cx) {
            return;
        }
        if !event.is_held
            && (self.voice.state.is_active() || self.voice.hold_pending())
            && event.keystroke.key.eq_ignore_ascii_case("escape")
        {
            if self.voice.state.is_active() {
                self.composer_notice = Some("Dictation discarded".to_owned());
                self.cancel_voice_capture(cx);
            } else {
                self.cancel_pending_hold();
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn active_stop_error(&self) -> Option<String> {
        self.stop_error
            .as_ref()
            .filter(|(target, run, _)| *target == self.target && Some(*run) == self.active_run())
            .map(|(_, _, message)| message.clone())
    }

    fn composer_send_disabled_reason(
        &self,
        model_picker: &crate::shell::runtime_data::model_picker::ModelPicker,
        feedback: &super::ControlSendFeedback,
    ) -> Option<String> {
        model_picker
            .submission_blocker()
            .or_else(|| model_picker.first_load_blocker())
            .map(str::to_owned)
            .or_else(|| feedback.disabled_reason.clone())
            .or_else(|| {
                self.provider_recovery
                    .as_ref()
                    .filter(|_| !model_picker.is_loading())
                    .filter(|recovery| recovery.blocks_send || self.provider_recovery_busy)
                    .map(|recovery| recovery.message.clone())
            })
    }

    fn composer_control_feedback(&self) -> super::ControlSendFeedback {
        control_send_feedback(
            self.control,
            matches!(
                &self.seat.current_task,
                ViewAvailability::Available(Some(_))
            ),
            super::unknown_run_blocks_send(&self.seat.current_run),
            &self.seat.display_name,
        )
    }

    fn composer_pill(&mut self, window: &mut Window, cx: &mut Context<Self>) -> ComposerPill {
        let is_run_unknown = super::unknown_run_blocks_send(&self.seat.current_run);
        let feedback = self.composer_control_feedback();
        let (voice_state, voice_status) = self.voice_presentation(cx);
        let voice_unavailable = self.voice_model_availability.is_missing();
        self.model_picker.update(cx, |picker, cx| {
            picker.set_target(self.data.clone(), Some(self.target.seat), cx);
        });
        let recovery_notice = self.recovery_notice(cx);
        let has_recovery_notice = recovery_notice.is_some();
        let provider_recovery_primary =
            !is_run_unknown && self.provider_recovery_blocks_send_now(cx);
        self.sync_recovery_focus(recovery_notice.as_ref(), window, cx);
        self.sync_send_blocked_placeholder(window, cx);
        let model_picker = self.model_picker.read(cx);
        let send_disabled_reason = self.composer_send_disabled_reason(model_picker, &feedback);
        ComposerPill::new(ComposerPillProps {
            id_prefix: "seat-chat".to_owned(),
            title: None,
            show_examples: false,
            editor: self.editor.clone(),
            input_label: format!("Message {}", self.seat.display_name),
            input_size: COMPOSER_INPUT_SIZE,
            send_label: "Send message".to_owned(),
            empty_send_label: "Send message unavailable: Write a message".to_owned(),
            max_width: CHAT_COLUMN_MAX_WIDTH,
            show_schedule: false,
            show_routine: false,
            routine_selected: false,
            project: None,
            seat: None,
            show_model_chip: true,
            model: model_picker.label(),
            model_chip_state: if provider_recovery_primary {
                crate::composer_pill::ModelChipState::Quiet
            } else {
                model_picker.chip_state()
            },
            model_status_quiet: false,
            model_status: None,
            reserve_model_status_line: false,
            model_choices: model_picker.choices(),
            model_menu_open: model_picker.open,
            model_menu: model_picker.menu.clone(),
            model_menu_status: model_picker
                .error
                .clone()
                .or_else(|| model_picker.status.clone())
                .or_else(|| model_picker.credential_notice.clone()),
            recovery_notice,
            error: composer_error(
                self.control_error.clone(),
                feedback.inline_notice,
                self.composer_error.clone(),
                self.active_stop_error(),
                (!has_recovery_notice)
                    .then(|| model_picker.error.clone())
                    .flatten(),
            ),
            send_disabled_reason,
            notice: self
                .composer_notice
                .clone()
                .or_else(|| {
                    (!has_recovery_notice)
                        .then(|| model_picker.notice())
                        .flatten()
                })
                .or_else(|| {
                    (!matches!(&self.seat.current_run, ViewAvailability::Unknown))
                        .then_some(feedback.notice)
                        .flatten()
                }),
            progress: None,
            sending: self.composer_sending,
            model_picker_enabled: true,
            theme: self.theme,
            schedule_focus: self.schedule_focus.clone(),
            routine_focus: self.schedule_focus.clone(),
            focus_handles: self.composer_focus_handles.clone(),
            focus_mode: ComposerFocusMode::Inline,
        })
        .voice_controls(voice_state, voice_status)
        .voice_disabled_reason(
            voice_unavailable.then(|| super::voice::MODEL_MISSING_TOOLTIP.to_owned()),
        )
        .voice_record_enabled(crate::voice_controls::voice_record_enabled(
            voice_unavailable,
        ))
        .handlers(Self::voice_composer_handlers(cx))
    }
}

impl Render for SeatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let composer = self.composer_pill(window, cx);
        div()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key.eq_ignore_ascii_case("escape")
                    && !event.is_held
                    && event.keystroke.modifiers == gpui::Modifiers::default()
                    && let Some(run) = this.active_run()
                {
                    let target = this.target;
                    this.stop_run(target, run, cx);
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(self.theme.bg)
            .child(self.render_header(window, cx))
            .child(self.todo_view.clone())
            .child(self.transcript.clone())
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .child(composer),
            )
    }
}

impl SeatView {
    /// Typing stays possible so drafts keep saving, but the placeholder says what to do first.
    fn sync_send_blocked_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let send_blocked = !super::unknown_run_blocks_send(&self.seat.current_run)
            && self.provider_recovery_blocks_send_now(cx);
        if send_blocked == self.send_blocked_placeholder {
            return;
        }
        self.send_blocked_placeholder = send_blocked;
        let name = self.seat.display_name.clone();
        let placeholder = if send_blocked {
            format!("Connect a provider to message {name}")
        } else {
            format!("Message {name}…")
        };
        self.editor.update(cx, |editor, editor_cx| {
            editor.set_placeholder(placeholder, window, editor_cx);
        });
    }
    fn provider_recovery_blocks_send_now(&self, cx: &Context<Self>) -> bool {
        !self.model_picker.read(cx).is_loading()
            && self
                .provider_recovery
                .as_ref()
                .is_some_and(|recovery| recovery.blocks_send || self.provider_recovery_busy)
    }

    fn recovery_notice(&self, cx: &mut Context<Self>) -> Option<ComposerRecoveryNotice> {
        let is_run_unknown = matches!(&self.seat.current_run, hull_core::ViewAvailability::Unknown);
        // The route is unknown until the saved model selection loads, so say nothing yet.
        let model_loading = self.model_picker.read(cx).is_loading();
        let mut notice = self
            .provider_recovery
            .as_ref()
            .filter(|_| !model_loading)
            .map(|recovery| ComposerRecoveryNotice {
                message: recovery.message.clone(),
                action_label: if self.provider_recovery_busy {
                    "Working…".to_owned()
                } else {
                    recovery.action_label.clone()
                },
                actions: recovery
                    .actions
                    .iter()
                    .map(|action| {
                        let action_for_listener = action.clone();
                        let label = match action {
                            super::provider_recovery::Action::Connect { provider_name, .. } => {
                                format!("Sign in to {provider_name}")
                            }
                            super::provider_recovery::Action::UseRoute {
                                provider_name, ..
                            } => format!("Use {provider_name}"),
                            super::provider_recovery::Action::Refresh { .. } => {
                                "Refresh provider settings".to_owned()
                            }
                        };
                        let listener = std::rc::Rc::new(cx.listener(move |this, _, window, cx| {
                            let restore_focus = this
                                .composer_focus_handles
                                .recovery_actions
                                .iter()
                                .any(|focus| focus.is_focused(window));
                            this.run_provider_recovery_action(
                                action_for_listener.clone(),
                                restore_focus,
                                cx,
                            );
                        }));
                        ComposerRecoveryAction { label, listener }
                    })
                    .collect(),
                busy: self.provider_recovery_busy,
            });
        if is_run_unknown {
            let unknown_message = super::unknown_run_send_message(&self.seat.display_name);
            let refresh_action = self.refresh_project_home.as_ref().map(|listener| {
                crate::composer_pill::ComposerRecoveryAction {
                    label: "Refresh".to_owned(),
                    listener: listener.clone(),
                }
            });
            if let Some(notice) = notice.as_mut() {
                notice.message = format!("{} {unknown_message}", notice.message);
                if let Some(action) = refresh_action {
                    if notice.action_label.trim().is_empty() {
                        "Refresh".clone_into(&mut notice.action_label);
                    }
                    notice.actions.push(action);
                } else if notice.actions.is_empty() && !notice.busy {
                    notice.action_label.clear();
                }
            } else {
                notice = Some(ComposerRecoveryNotice {
                    message: unknown_message,
                    action_label: if refresh_action.is_some() {
                        "Refresh".to_owned()
                    } else {
                        String::new()
                    },
                    actions: refresh_action.into_iter().collect(),
                    busy: false,
                });
            }
        }
        notice
    }
}

impl SeatView {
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
    use super::{composer_error, header_role};

    #[test]
    fn seat_header_capitalizes_roles_and_keeps_the_project_lead_name() {
        assert_eq!(header_role("designer"), "Designer");
        assert_eq!(header_role("operator"), "Project lead");
        assert_eq!(header_role("Project Lead"), "Project Lead");
    }

    #[test]
    fn seat_control_errors_reach_composer_feedback() {
        assert_eq!(
            composer_error(
                Some("Could not take control. Try again.".to_owned()),
                Some("A lower-priority notice".to_owned()),
                Some("A composer error".to_owned()),
                None,
                None,
            ),
            Some("Could not take control. Try again.".to_owned())
        );
    }
}
