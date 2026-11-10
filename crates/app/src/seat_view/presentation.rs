use crate::theme::ActiveHullTheme as _;
use gpui::{ClipboardItem, Context, Entity, Focusable, Render, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
};
use hull_core::{SeatUsage, UsageCoverage, ViewAvailability};

use crate::{
    composer_pill::{
        Composer, ComposerEvent, ComposerRecoveryNotice, ComposerStatus, ModelChipState,
        VoiceAction,
    },
    theme::{META_SIZE, TITLE_SIZE, spacing},
};

use super::{RuntimeSeatView, SeatView};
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

    fn render_seat_overflow(&self, window: &Window, cx: &gpui::App) -> impl IntoElement {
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
        crate::theme::focus_ring(div().child(overflow), &self.overflow_focus, window, cx)
    }

    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match &self.seat.current_task {
            ViewAvailability::Available(Some(task)) => task.title.clone(),
            _ => self.seat.display_name.clone(),
        };
        let metadata = [
            self.role.as_deref().map(header_role),
            model_label(&self.seat).map(str::to_owned),
            cost_label(&self.seat.usage),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let seat_status = crate::fixtures::app_seat_status_for_view(&self.seat);
        let status = div()
            .flex()
            .justify_center()
            .child(crate::components::status_chip(
                seat_status,
                format!("seat-view-status-{}", self.target.seat),
                cx,
            ))
            .into_any_element();
        let stop_action = self.stop_action(cx);
        let overflow = self.render_seat_overflow(window, cx);

        div()
            .w_full()
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .border_b_1()
            .border_color(cx.hull_theme().border)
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
                            .text_color(cx.hull_theme().text)
                            .child(title),
                    )
                    .child(status)
                    .when_some(stop_action, gpui::ParentElement::child)
                    .child(overflow),
            )
            .child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_size(px(META_SIZE))
                    .text_color(cx.hull_theme().text_muted)
                    .child(metadata),
            )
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
        model_picker: &crate::runtime_data::model_picker::ModelPicker,
    ) -> Option<String> {
        if super::unknown_run_blocks_send(&self.seat.current_run) {
            return Some(super::unknown_run_send_message(&self.seat.display_name));
        }
        model_picker
            .submission_blocker()
            .or_else(|| model_picker.first_load_blocker())
            .map(str::to_owned)
            .or_else(|| {
                self.provider_recovery
                    .as_ref()
                    .filter(|_| !model_picker.is_loading())
                    .filter(|recovery| recovery.blocks_send || self.provider_recovery_busy)
                    .map(|recovery| recovery.message.clone())
            })
    }

    fn sync_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_run_unknown = super::unknown_run_blocks_send(&self.seat.current_run);
        let (voice_state, voice_status) = self.voice_presentation(cx);
        self.model_picker.update(cx, |picker, cx| {
            picker.set_target(self.data.clone(), Some(self.target.seat), cx);
        });
        let recovery_notice = self.recovery_notice(cx);
        let has_recovery_notice = recovery_notice.is_some();
        let provider_recovery_primary =
            !is_run_unknown && self.provider_recovery_blocks_send_now(cx);
        self.sync_send_blocked_placeholder(window, cx);
        let model_picker = self.model_picker.read(cx);
        let status = ComposerStatus {
            input_label: format!("Message {}", self.seat.display_name),
            model: model_picker.label(),
            model_chip_state: if provider_recovery_primary {
                ModelChipState::Quiet
            } else {
                model_picker.chip_state()
            },
            model_choices: model_picker.choices(),
            model_menu_open: model_picker.open,
            model_menu: model_picker.menu.clone(),
            model_menu_status: model_picker
                .error
                .clone()
                .or_else(|| model_picker.status.clone())
                .or_else(|| model_picker.credential_notice.clone()),
            recovery_notice,
            error: self.composer_error.clone().or(self.active_stop_error()).or(
                (!has_recovery_notice)
                    .then(|| model_picker.error.clone())
                    .flatten(),
            ),
            send_disabled_reason: self.composer_send_disabled_reason(model_picker),
            editor_disabled: self.composer_sending,
            notice: self.composer_notice.clone().or_else(|| {
                (!has_recovery_notice)
                    .then(|| model_picker.notice(Some(self.seat.display_name.as_str())))
                    .flatten()
            }),
            sending: self.composer_sending,
            voice_state,
            voice_status,
            voice_model_missing: self.voice_model_availability.is_missing(),
            ..ComposerStatus::default()
        };
        self.composer
            .update(cx, |composer, cx| composer.set_status(status, cx));
    }

    pub(super) fn on_composer_event(
        &mut self,
        _: &Entity<Composer>,
        event: &ComposerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComposerEvent::Send => self.send_message(cx),
            ComposerEvent::ModelMenuOpen(open) => self
                .model_picker
                .update(cx, |picker, cx| picker.set_open(*open, cx)),
            ComposerEvent::ModelChanged(target) => self
                .model_picker
                .update(cx, |picker, cx| picker.select(target.clone(), cx)),
            ComposerEvent::RecoveryAction(index) => self.run_recovery_action(*index, window, cx),
            ComposerEvent::Voice(action) => match action {
                VoiceAction::Record => self.begin_voice_capture(cx),
                VoiceAction::Stop => self.stop_voice_capture(cx),
                VoiceAction::Cancel => self.cancel_voice_capture(cx),
                VoiceAction::Discard => self.discard_voice_draft(window, cx),
                VoiceAction::HoldPress => self.hold_press(cx),
                VoiceAction::HoldRelease => self.hold_button_release(cx),
            },
            _ => {}
        }
    }
}

impl Render for SeatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_composer(window, cx);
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
            .bg(cx.hull_theme().bg)
            .child(self.render_header(window, cx))
            .child(self.todo_view.clone())
            .child(self.transcript.clone())
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .capture_key_down(cx.listener(
                        |this, event: &gpui::KeyDownEvent, window, cx| {
                            this.handle_voice_key_down(event, window, cx);
                        },
                    ))
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .child(self.composer.clone()),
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

    fn recovery_notice(&self, cx: &Context<Self>) -> Option<ComposerRecoveryNotice> {
        if super::unknown_run_blocks_send(&self.seat.current_run) {
            let has_refresh = self.refresh_project_home.is_some();
            return Some(ComposerRecoveryNotice {
                message: super::unknown_run_send_message(&self.seat.display_name),
                action_label: if has_refresh { "Refresh" } else { "" }.to_owned(),
                actions: if has_refresh {
                    vec!["Refresh".to_owned()]
                } else {
                    Vec::new()
                },
                busy: false,
            });
        }

        // The route is unknown until the saved model selection loads, so say nothing yet.
        self.provider_recovery
            .as_ref()
            .filter(|_| !self.model_picker.read(cx).is_loading())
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
                    .map(|action| match action {
                        super::provider_recovery::Action::Connect { provider_name, .. } => {
                            format!("Sign in to {provider_name}")
                        }
                        super::provider_recovery::Action::UseRoute { provider_name, .. } => {
                            format!("Use {provider_name}")
                        }
                        super::provider_recovery::Action::Refresh { .. } => {
                            "Refresh provider settings".to_owned()
                        }
                    })
                    .collect(),
                busy: self.provider_recovery_busy,
            })
    }

    fn run_recovery_action(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if super::unknown_run_blocks_send(&self.seat.current_run) {
            if let Some(refresh) = &self.refresh_project_home {
                refresh(&gpui::ClickEvent::default(), window, cx);
            }
            return;
        }
        let Some(action) = self
            .provider_recovery
            .as_ref()
            .and_then(|recovery| recovery.actions.get(index))
            .cloned()
        else {
            return;
        };
        if matches!(action, super::provider_recovery::Action::Connect { .. }) {
            window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx);
            return;
        }
        let restore_focus = self.composer.read(cx).recovery_action_focused(window);
        self.run_provider_recovery_action(action, restore_focus, cx);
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
    use super::header_role;

    #[test]
    fn seat_header_capitalizes_roles_and_keeps_the_project_lead_name() {
        assert_eq!(header_role("designer"), "Designer");
        assert_eq!(header_role("operator"), "Project lead");
        assert_eq!(header_role("Project Lead"), "Project Lead");
    }
}
