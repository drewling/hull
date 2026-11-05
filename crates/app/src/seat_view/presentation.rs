use std::rc::Rc;

use gpui::{ClipboardItem, Context, Render, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
};
use hull_core::ViewAvailability;

#[cfg(target_os = "macos")]
use crate::composer_pill::Listener;
use crate::{
    components::{empty_state_note, loading_state},
    composer_pill::{
        ComposerFocusMode, ComposerPill, ComposerPillHandlers, ComposerPillProps,
        ComposerRecoveryAction, ComposerRecoveryNotice,
    },
    theme::{BODY_SIZE, META_SIZE, TITLE_SIZE, spacing},
};

use super::{
    CONTROL_CHIP_WIDTH, ControlPresentation, HeldDeliveryReview, SeatView, control_send_feedback,
};
use crate::voice_capture::VoiceHost;

impl SeatView {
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

    fn sync_recovery_focus(
        &mut self,
        notice: Option<&ComposerRecoveryNotice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = notice.map_or(0, |notice| notice.actions.len());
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
            self.role.as_deref().map(|role| match role {
                "operator" | "lead" => "Project lead".to_owned(),
                other => other.to_owned(),
            }),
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

    fn held_delivery_notice(&self, count: u64) -> impl IntoElement {
        div()
            .px(px(spacing::MD))
            .py(px(spacing::XS))
            .text_size(px(META_SIZE))
            .text_color(self.theme.text_muted)
            .child(format!(
                "Automatic messages wait while you have control · {count} {} waiting",
                if count == 1 { "message" } else { "messages" }
            ))
    }

    fn held_delivery_review_section(&self, cx: &Context<Self>) -> Option<gpui::AnyElement> {
        let count = super::known_held_count(&self.seat);
        let review = &self.held_delivery_review;
        if count == Some(0) && review.items.is_empty() && !review.loading && review.error.is_none()
        {
            return None;
        }

        let mut section = div()
            .id("seat-held-delivery-review")
            .w_full()
            .max_h(px(spacing::XL * 5.0))
            .overflow_y_scroll()
            .px(px(spacing::MD))
            .py(px(spacing::XS))
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(self.theme.border)
            .bg(self.theme.surface)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .py(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(self.theme.text)
                            .child("Waiting messages"),
                    )
                    .when_some(count.filter(|count| *count > 0), |row, count| {
                        row.child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(self.theme.text_muted)
                                .child(count.to_string()),
                        )
                    }),
            );

        if let Some(error) = &self.held_delivery_action_error {
            section = section.child(
                div()
                    .py(px(spacing::XXS))
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.status_error)
                    .child(error.clone()),
            );
        }

        if let Some(error) = &review.error {
            section = section.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(spacing::SM))
                    .py(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.status_error)
                    .child(error.clone())
                    .child(
                        Button::new("seat-held-delivery-review-retry")
                            .label("Retry")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.load_held_delivery_review(cx);
                            })),
                    ),
            );
        }
        if review.loading {
            section = section.child(loading_state("Loading waiting messages…", &self.theme));
        }
        if !review.items.is_empty() {
            section = section.children(
                review
                    .items
                    .iter()
                    .map(|item| self.held_delivery_review_row(item, cx)),
            );
        } else if !review.loading && review.error.is_none() {
            section = section.child(empty_state_note("No messages waiting.", &self.theme));
        }

        Some(section.into_any_element())
    }

    fn held_delivery_review_row(
        &self,
        item: &HeldDeliveryReview,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let record = item.record.clone();
        let delivery = record.id;
        let revision = record.revision;
        let matching_context = self.held_delivery.as_ref().is_some_and(|held| {
            held.delivery == delivery
                && held.seat == record.seat
                && held.revision == record.revision
        });
        let send_busy = self.held_delivery_action_busy
            == Some(super::HeldDeliveryAction::Sending(delivery))
            && matching_context;
        let actions_busy = self.held_delivery_action_busy.is_some();
        let send_tooltip = if self.control != ControlPresentation::Observing {
            "Hand back before sending this message"
        } else if super::unknown_run_blocks_send(&self.seat.current_run) {
            "Seat status is unknown, so sending is paused"
        } else {
            "Send this waiting message to the seat"
        };

        let mut actions = div().flex().items_center().gap(px(spacing::XS));
        if matching_context {
            actions = actions.child(
                Button::new(format!("seat-held-send-{delivery}"))
                    .label(if send_busy { "Sending…" } else { "Send" })
                    .small()
                    .primary()
                    .disabled(
                        actions_busy
                            || self.control != ControlPresentation::Observing
                            || super::unknown_run_blocks_send(&self.seat.current_run),
                    )
                    .tooltip(send_tooltip)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.submit_held_delivery(delivery, revision, cx);
                    })),
            );
        } else {
            actions = actions.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.text_muted)
                    .child("Can't send from here"),
            );
        }

        actions = actions.child(
            Button::new(format!("seat-held-discard-{delivery}"))
                .label(
                    if self.held_delivery_action_busy
                        == Some(super::HeldDeliveryAction::Discarding(delivery))
                    {
                        "Discarding…"
                    } else {
                        "Discard"
                    },
                )
                .small()
                .ghost()
                .disabled(actions_busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.discard_held_delivery(record.clone(), cx);
                })),
        );

        let message_text = item
            .text
            .clone()
            .unwrap_or_else(|| "Message content unavailable".to_owned());

        div()
            .w_full()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(spacing::MD))
            .py(px(spacing::XS))
            .border_t_1()
            .border_color(self.theme.border)
            .child(
                div()
                    .min_w_0()
                    .flex_grow(1.0)
                    .text_size(px(BODY_SIZE))
                    .text_color(self.theme.text)
                    .line_clamp(3)
                    .child(message_text),
            )
            .child(actions)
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

    fn model_load_disabled_reason(
        model_picker: &crate::shell::runtime_data::model_picker::ModelPicker,
    ) -> Option<String> {
        model_picker
            .submission_blocker()
            .or_else(|| model_picker.first_load_blocker())
            .map(str::to_owned)
    }

    fn composer_pill(&mut self, window: &mut Window, cx: &mut Context<Self>) -> ComposerPill {
        let feedback = self.composer_control_feedback();
        let (voice_state, voice_status) = self.voice_presentation(cx);
        let voice_unavailable = self.voice_model_availability.is_missing();
        self.model_picker.update(cx, |picker, cx| {
            picker.set_target(self.data.clone(), Some(self.target.seat), cx);
        });
        let recovery_notice = self.recovery_notice(cx);
        self.sync_recovery_focus(recovery_notice.as_ref(), window, cx);
        self.sync_send_blocked_placeholder(window, cx);
        let model_picker = self.model_picker.read(cx);
        ComposerPill::new(ComposerPillProps {
            id_prefix: "seat-chat".to_owned(),
            editor: self.editor.clone(),
            input_label: format!("Message {}", self.seat.display_name),
            send_label: "Send message".to_owned(),
            empty_send_label: "Send message unavailable: Write a message".to_owned(),
            max_width: 720.,
            show_schedule: false,
            show_routine: false,
            routine_selected: false,
            project: None,
            seat: None,
            model: model_picker.label(),
            model_chip_state: model_picker.chip_state(),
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
            error: self
                .control_error
                .clone()
                .or(feedback.inline_notice)
                .or_else(|| self.composer_error.clone())
                .or_else(|| self.active_stop_error())
                .or_else(|| model_picker.error.clone()),
            send_disabled_reason: Self::model_load_disabled_reason(model_picker)
                .or(feedback.disabled_reason)
                .or_else(|| {
                    self.provider_recovery
                        .as_ref()
                        .filter(|_| !model_picker.is_loading())
                        .filter(|recovery| recovery.blocks_send || self.provider_recovery_busy)
                        .map(|recovery| recovery.message.clone())
                }),
            notice: self
                .composer_notice
                .clone()
                .or_else(|| model_picker.notice())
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
        .handlers(ComposerPillHandlers {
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
        })
    }
}

impl Render for SeatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let composer = self.composer_pill(window, cx);
        let held_count = match self.seat.delivery.held_delivery_count {
            ViewAvailability::Available(count) if count > 0 => Some(count),
            _ => None,
        };
        let held_review = self.held_delivery_review_section(cx);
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
            .when(
                self.control == ControlPresentation::YouHaveControl,
                |this| {
                    this.when_some(held_count, |this, count| {
                        this.child(self.held_delivery_notice(count))
                    })
                },
            )
            .when_some(held_review, gpui::ParentElement::child)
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
        let send_blocked = self.provider_recovery_blocks_send_now(cx);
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
                .is_some_and(|recovery| recovery.blocks_send)
    }

    fn recovery_notice(&self, cx: &mut Context<Self>) -> Option<ComposerRecoveryNotice> {
        let is_run_unknown = matches!(&self.seat.current_run, ViewAvailability::Unknown);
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
                    notice.actions.push(action);
                }
            } else {
                notice = Some(ComposerRecoveryNotice {
                    message: unknown_message,
                    action_label: "Refresh".to_owned(),
                    actions: refresh_action.into_iter().collect(),
                    busy: false,
                });
            }
        }
        notice
    }
}
