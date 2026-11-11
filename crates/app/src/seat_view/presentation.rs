use crate::theme::ActiveHullTheme as _;
use gpui::{ClipboardItem, Context, Entity, Focusable, Render, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
};
use hull_core::ViewAvailability;

use crate::{
    composer_pill::{
        Composer, ComposerEvent, ComposerRecoveryNotice, ComposerStatus, ModelChipState,
    },
    theme::{CHAT_COLUMN_MAX_WIDTH, META_SIZE, TITLE_SIZE, spacing},
};

use super::{RuntimeSeatView, SeatView};

fn header_role(role: &str) -> String {
    if role.eq_ignore_ascii_case("operator") {
        return "Operator".to_owned();
    }
    if role.eq_ignore_ascii_case("lead") {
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
        let Some(seat) = self.seat() else {
            return div()
                .w_full()
                .px(px(spacing::MD))
                .py(px(spacing::SM))
                .text_size(px(TITLE_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Hull")
                .into_any_element();
        };
        let title = match &seat.current_task {
            ViewAvailability::Available(Some(task)) => task.title.clone(),
            _ => seat.display_name.clone(),
        };
        let metadata = [
            self.role
                .as_deref()
                .filter(|role| !role.eq_ignore_ascii_case(&title))
                .map(header_role),
            model_label(seat).map(str::to_owned),
            crate::format::usage_label(&seat.usage),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let seat_status = crate::fixtures::app_seat_status_for_view(seat);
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
            .into_any_element()
    }
}

impl SeatView {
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
        if super::unknown_run_blocks_send(&self.current_run) {
            return Some(super::unknown_run_send_message(self.seat_name()));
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
        let is_run_unknown = super::unknown_run_blocks_send(&self.current_run);
        if let (Some(picker), Some((project, _))) = (&self.model_picker, &self.project_seat) {
            picker.update(cx, |picker, cx| {
                picker.set_target(project.clone(), Some(self.target.seat), cx)
            });
        }
        let recovery_notice = self.recovery_notice(cx);
        let has_recovery_notice = recovery_notice.is_some();
        let provider_recovery_primary =
            !is_run_unknown && self.provider_recovery_blocks_send_now(cx);
        self.sync_send_blocked_placeholder(window, cx);
        let picker = self.model_picker.as_ref().map(|picker| picker.read(cx));
        let status = ComposerStatus {
            input_label: format!("Message {}", self.seat_name()),
            model: picker.map_or_else(Default::default, |picker| picker.label()),
            model_chip_state: picker.map_or(ModelChipState::Quiet, |picker| {
                if provider_recovery_primary {
                    ModelChipState::Quiet
                } else {
                    picker.chip_state()
                }
            }),
            model_choices: picker.map_or_else(Default::default, |picker| picker.choices()),
            model_menu_open: picker.is_some_and(|picker| picker.open),
            model_menu: picker.map_or_else(Default::default, |picker| picker.menu.clone()),
            model_menu_status: picker.and_then(|picker| {
                picker
                    .error
                    .clone()
                    .or_else(|| picker.status.clone())
                    .or_else(|| picker.credential_notice.clone())
            }),
            recovery_notice,
            error: self
                .composer_error
                .clone()
                .or(self.active_stop_error())
                .or_else(|| {
                    (!has_recovery_notice)
                        .then(|| picker.and_then(|picker| picker.error.clone()))
                        .flatten()
                }),
            send_disabled_reason: if let Some(picker) = picker {
                self.composer_send_disabled_reason(picker)
            } else if is_run_unknown {
                Some(super::unknown_run_send_message(self.seat_name()))
            } else {
                self.provider_recovery
                    .as_ref()
                    .filter(|recovery| recovery.blocks_send || self.provider_recovery_busy)
                    .map(|recovery| recovery.message.clone())
            },
            editor_disabled: self.composer_sending,
            notice: self.composer_notice.clone().or_else(|| {
                (!has_recovery_notice)
                    .then(|| picker.and_then(|picker| picker.notice(Some(self.seat_name()))))
                    .flatten()
            }),
            sending: self.composer_sending,
            stop_active: self.target.project.is_none() && self.active_run().is_some(),
            stop_disabled: self.stop_requested_for.is_some(),
            context_usage: self
                .target
                .project
                .is_none()
                .then(|| self.transcript.read(cx).context_usage().unwrap_or_default()),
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
            ComposerEvent::ModelMenuOpen(open) => {
                if let Some(picker) = &self.model_picker {
                    picker.update(cx, |picker, cx| picker.set_open(*open, cx));
                }
            }
            ComposerEvent::ModelChanged(target) => {
                if let Some(picker) = &self.model_picker {
                    picker.update(cx, |picker, cx| picker.select(target.clone(), cx));
                }
            }
            ComposerEvent::Stop => {
                if let Some(run) = self.active_run() {
                    self.stop_run(self.target, run, cx);
                }
            }
            ComposerEvent::RecoveryAction(index) => self.run_recovery_action(*index, window, cx),
            _ => {}
        }
    }
}

impl SeatView {
    fn render_chat_body(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let empty_hull = self.target.project.is_none()
            && !self.composer_sending
            && self.active_run().is_none()
            && self.transcript.read(cx).is_empty();
        let composer = div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .child(self.composer.clone())
            .when(
                self.composer_error.is_some()
                    && self.pending_sent_draft.is_some()
                    && self.active_run().is_none()
                    && !self.composer_sending
                    && !super::unknown_run_blocks_send(&self.current_run),
                |composer| {
                    composer.child(
                        Button::new("seat-chat-retry")
                            .debug_selector(|| "seat-chat-retry".to_owned())
                            .label("Retry")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|view, _, _, cx| view.send_message(cx))),
                    )
                },
            );
        if empty_hull {
            self.render_empty_hull(composer, cx)
        } else {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.transcript.clone())
                .child(composer)
                .into_any_element()
        }
    }

    fn render_empty_hull(&self, composer: gpui::Div, cx: &mut Context<Self>) -> gpui::AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child("Start a conversation with Hull.")
            .child(composer)
            .child(
                div()
                    .w_full()
                    .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                    .px(px(spacing::MD))
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(spacing::XS))
                    .children(
                        [
                            ("hull-prompt-projects", "Summarize my projects"),
                            ("hull-prompt-priorities", "What needs my attention?"),
                            ("hull-prompt-next", "Help me plan what to do next"),
                        ]
                        .into_iter()
                        .map(|(id, prompt)| {
                            Button::new(id)
                                .debug_selector(move || id.to_owned())
                                .label(prompt)
                                .small()
                                .ghost()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.editor.update(cx, |editor, cx| {
                                        editor.set_value(prompt, window, cx);
                                        editor.focus_handle(cx).focus(window, cx);
                                    });
                                }))
                        }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for SeatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_composer(window, cx);
        let body = self.render_chat_body(cx);
        div()
            .key_context("SeatChat")
            .on_action(
                cx.listener(|this, _: &crate::keymap::FindInChat, window, cx| {
                    this.transcript
                        .update(cx, |transcript, cx| transcript.open_find(window, cx));
                }),
            )
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if cx
                    .try_global::<crate::keymap::KeymapState>()
                    .is_some_and(|state| {
                        crate::keymap::matches_state(
                            event,
                            crate::keymap::ActionId::FindInChat,
                            state,
                        )
                    })
                {
                    window.dispatch_action(Box::new(crate::keymap::FindInChat), cx);
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key.eq_ignore_ascii_case("escape")
                    && event.keystroke.modifiers == gpui::Modifiers::default()
                    && this
                        .transcript
                        .update(cx, |transcript, cx| transcript.close_find(window, cx))
                {
                    cx.stop_propagation();
                    return;
                }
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
            .when_some(self.todo_view.clone(), gpui::ParentElement::child)
            .child(body)
    }
}

impl SeatView {
    /// Typing stays possible so drafts keep saving, but the placeholder says what to do first.
    fn sync_send_blocked_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let send_blocked = !super::unknown_run_blocks_send(&self.current_run)
            && self.provider_recovery_blocks_send_now(cx);
        if send_blocked == self.send_blocked_placeholder {
            return;
        }
        self.send_blocked_placeholder = send_blocked;
        let name = self.seat_name().to_owned();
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
        self.model_picker
            .as_ref()
            .is_none_or(|picker| !picker.read(cx).is_loading())
            && self
                .provider_recovery
                .as_ref()
                .is_some_and(|recovery| recovery.blocks_send || self.provider_recovery_busy)
    }

    fn recovery_notice(&self, cx: &Context<Self>) -> Option<ComposerRecoveryNotice> {
        if super::unknown_run_blocks_send(&self.current_run) {
            let has_refresh = self.refresh_project_home.is_some();
            return Some(ComposerRecoveryNotice {
                message: super::unknown_run_send_message(self.seat_name()),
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
            .filter(|_| {
                self.model_picker
                    .as_ref()
                    .is_none_or(|picker| !picker.read(cx).is_loading())
            })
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
        if super::unknown_run_blocks_send(&self.current_run) {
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

#[cfg(test)]
mod tests {
    use super::header_role;

    #[test]
    fn seat_header_capitalizes_roles_and_keeps_the_project_lead_name() {
        assert_eq!(header_role("designer"), "Designer");
        assert_eq!(header_role("operator"), "Operator");
        assert_eq!(header_role("lead"), "Project lead");
        assert_eq!(header_role("Project Lead"), "Project Lead");
    }
}
