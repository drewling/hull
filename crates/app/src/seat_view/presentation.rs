use crate::theme::ActiveHullTheme as _;
use gpui::{ClipboardItem, Context, Entity, Focusable, Render, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
};

use crate::{
    composer_pill::{
        Composer, ComposerEvent, ComposerRecoveryNotice, ComposerStatus, ModelChipState,
    },
    theme::{META_SIZE, TITLE_SIZE, spacing},
};

use super::{RuntimeSeatView, SeatView};

pub(super) fn turn_failure_message(
    result: &Result<
        Result<hull_core::RunState, hull_runtime::RuntimeError>,
        tokio::sync::oneshot::error::RecvError,
    >,
) -> Option<String> {
    match result {
        Ok(Err(hull_runtime::RuntimeError::Provider(error))) => {
            let source = match error {
                hull_runtime::ProviderError::HttpResponse { source, .. } => source.as_ref(),
                other => other,
            };
            Some(match source {
                hull_runtime::ProviderError::Authentication => "Hull couldn't verify the provider connection.",
                hull_runtime::ProviderError::RateLimited { .. } => "The provider is receiving too many requests. Check the transcript before sending again.",
                _ => "The provider could not complete the response. Check the transcript before sending again.",
            }.to_owned())
        }
        Ok(Err(hull_runtime::RuntimeError::ProjectRootChanged)) => Some(
            "Project folder changed or is unavailable. Reopen it before trying again.".to_owned(),
        ),
        Ok(Err(_))
        | Ok(Ok(hull_core::RunState::Failed | hull_core::RunState::Interrupted))
        | Err(_) => Some(
            "The response could not be completed. Check the transcript before sending again."
                .to_owned(),
        ),
        _ => None,
    }
}
/// The role line of a seat header, or nothing when the title already says it ("Designer" over
/// "Designer").
fn header_role(role: &str, title: &str) -> Option<String> {
    let mut characters = role.chars();
    let role: String = characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    });
    (!role.eq_ignore_ascii_case(title)).then_some(role)
}

impl SeatView {
    pub(crate) fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(crate) fn insert_palette_command(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_sending || self.dictation_active(cx) {
            self.composer_notice =
                Some("Finish the current composer action before inserting a command.".to_owned());
            cx.notify();
            return;
        }
        let existing = self.editor.read(cx).value().to_string();
        let text = if existing.is_empty() {
            format!("{command} ")
        } else {
            format!("{command}\n{existing}")
        };
        self.editor.update(cx, |editor, cx| {
            editor.replace_all(&text, window, cx);
            editor.set_selected_range(text.len()..text.len(), cx);
        });
        if !existing.is_empty() {
            self.composer_notice = Some(
                "Command inserted before your existing draft. Review before sending.".to_owned(),
            );
        }
        self.focus_composer(window, cx);
        cx.notify();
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
                .flex()
                .justify_center()
                .border_b_1()
                .border_color(cx.hull_theme().border)
                .child(
                    div()
                        .w(px(crate::theme::CHAT_COLUMN_MAX_WIDTH))
                        .max_w_full()
                        .min_w_0()
                        .px(px(spacing::MD))
                        .py(px(spacing::SM))
                        .text_size(px(TITLE_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("Hull")
                        .when(self.away, |header| {
                            header.child(
                                div()
                                    .text_size(px(META_SIZE))
                                    .text_color(cx.hull_theme().accent)
                                    .child("Away is on"),
                            )
                        }),
                )
                .into_any_element();
        };
        let title = match &seat.current_task {
            Ok(Some(task)) => task.title.clone(),
            _ => seat.display_name.clone(),
        };
        let metadata = [
            self.role
                .as_deref()
                .and_then(|role| header_role(role, &title)),
            model_label(seat).map(str::to_owned),
            crate::format::usage_label(&seat.usage),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let seat_status = crate::view_model::app_seat_status_for_view(seat);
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
            .flex()
            .justify_center()
            .border_b_1()
            .border_color(cx.hull_theme().border)
            .child(
                div()
                    .w(px(crate::theme::CHAT_COLUMN_MAX_WIDTH))
                    .max_w_full()
                    .min_w_0()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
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
                    ),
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
        model_picker: &crate::model_picker::ModelPicker,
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
                    .filter(|_| self.provider_recovery_ready(model_picker))
                    .filter(|recovery| recovery.blocks_send || self.provider_recovery_busy)
                    .map(|recovery| recovery.message.clone())
            })
    }

    fn sync_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_run_unknown = super::unknown_run_blocks_send(&self.current_run);
        if let Some(picker) = &self.model_picker {
            let data =
                crate::runtime_data::RuntimeModelData::new(self.data.clone(), self.target.project);
            picker.update(cx, |picker, cx| {
                picker.set_target(data, Some(self.target.seat), cx)
            });
        }
        let recovery_notice = self.recovery_notice(cx);
        let has_recovery_notice = recovery_notice.is_some();
        let provider_recovery_primary =
            !is_run_unknown && self.provider_recovery_blocks_send_now(cx);
        self.sync_send_blocked_placeholder(window, cx);
        let picker = self.model_picker.as_ref().map(|picker| picker.read(cx));
        let error = self
            .failed_sent_drafts
            .first()
            .map(|(_, error)| error.clone())
            .or_else(|| self.composer_error.clone())
            .or(self.active_stop_error())
            .or_else(|| picker.and_then(|picker| picker.error.clone()));
        let notice = self
            .schedule_block_reason()
            .map(str::to_owned)
            .or_else(|| self.composer_notice.clone())
            .or_else(|| {
                (error.is_none() && !has_recovery_notice)
                    .then(|| picker.and_then(|picker| picker.notice(Some(self.seat_name()))))
                    .flatten()
            });
        let status = ComposerStatus {
            input_label: format!("Message {}", self.seat_name()),
            routine_selected: self.schedule_selected,
            show_open_folder: self.showing_open_folder(cx),
            glow: self.transcript.read(cx).composer_glow(),
            open_folder_error: self.open_folder_error.clone(),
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
            model_menu_status: picker.and_then(|picker| picker.menu_status()),
            recovery_notice,
            error_action: self.failed_sent_drafts.first().map(|_| {
                if self.editor.read(cx).value().is_empty() {
                    "Edit and resend"
                } else {
                    "Copy message"
                }
            }),
            error,
            send_disabled_reason: if let Some(reason) = self.schedule_block_reason() {
                Some(reason.to_owned())
            } else if let Some(picker) = picker {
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
            notice,
            sending: self.composer_sending,
            stop_active: self.target.project.is_none() && self.active_run().is_some(),
            stop_disabled: self.stop_requested_for.is_some(),
            context_usage: (self.target.project.is_none()
                && self.target.seat == self.data.hull_seat_id())
            .then_some(self.context_usage),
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
            ComposerEvent::RoutineIntent(selected)
                if self.project_lead == Some(true)
                    || (!selected
                        && self.project_lead == Some(false)
                        && self.schedule_selected) =>
            {
                self.schedule_selected = *selected;
                let text = self.editor.read(cx).value().to_string();
                self.persist_draft(&text, cx);
                let lead = self.project_lead == Some(true);
                self.composer.update(cx, |composer, cx| {
                    composer.set_schedule_available(lead, false, cx)
                });
                cx.notify();
            }
            ComposerEvent::OpenFolder => cx.emit(super::SeatViewEvent::OpenFolder),
            ComposerEvent::Retry => {
                if let Some((failed, _)) = self.failed_sent_drafts.first() {
                    if self.editor.read(cx).value().is_empty() {
                        let text = failed.text.clone();
                        self.schedule_selected = failed.schedule;
                        self.persist_draft(&text, cx);
                        self.failed_sent_drafts.remove(0);
                        let shown = self.failed_sent_drafts.first().map(|(draft, _)| draft.run);
                        self.editor
                            .update(cx, |editor, cx| editor.set_value(text, window, cx));
                        self.transcript.update(cx, |transcript, cx| {
                            transcript.live_failure = shown;
                            cx.notify();
                        });
                        self.focus_composer(window, cx);
                    } else {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(failed.text.clone()));
                    }
                    cx.notify();
                }
            }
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

impl Render for SeatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_composer(window, cx);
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
            .child(self.transcript.clone())
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .when_some(
                        self.render_command_suggestions(cx),
                        gpui::ParentElement::child,
                    )
                    .child(self.composer.clone()),
            )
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
    fn provider_recovery_ready(&self, picker: &crate::model_picker::ModelPicker) -> bool {
        if matches!(
            self.data.provider_recovery_status(),
            hull_runtime::ProviderRecoveryStatus::NoRoute
        ) {
            return picker.has_no_configured_model();
        }
        !picker.is_loading()
    }

    fn provider_recovery_blocks_send_now(&self, cx: &Context<Self>) -> bool {
        self.model_picker
            .as_ref()
            .is_none_or(|picker| self.provider_recovery_ready(picker.read(cx)))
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
        // A known empty registry needs recovery even while the saved selection is loading.
        self.provider_recovery
            .as_ref()
            .filter(|_| {
                self.model_picker
                    .as_ref()
                    .is_none_or(|picker| self.provider_recovery_ready(picker.read(cx)))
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
                        super::provider_recovery::Action::OpenSettings => "Connect".to_owned(),
                        super::provider_recovery::Action::Refresh => "Refresh settings".to_owned(),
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
        match action {
            super::provider_recovery::Action::OpenSettings => {
                window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx);
            }
            super::provider_recovery::Action::Refresh => {
                let restore_focus = self.composer.read(cx).recovery_action_focused(window);
                self.run_provider_settings_refresh(restore_focus, cx);
            }
        }
    }
}

/// The model a person recognises. The store labels a seat "{route id} / {model}"; the route id is
/// an internal name, so only the model shows.
fn model_label(seat: &RuntimeSeatView) -> Option<&str> {
    match &seat.route_label {
        Ok(Some(label)) if !label.trim().is_empty() => Some(
            label
                .rsplit_once(" / ")
                .map_or(label.as_str(), |(_, model)| model),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{header_role, model_label};
    use hull_core::{
        ExecutionState, LastActivity, SeatAttention, SeatView as RuntimeSeatView, UsageSubject,
        UsageTotals, ViewError,
    };

    fn seat_with_route(route: &str) -> RuntimeSeatView {
        let seat = hull_core::SeatId::new();
        RuntimeSeatView {
            project: hull_core::ProjectId::new(),
            seat,
            pod: Err(ViewError::Unknown),
            display_name: "Seat".into(),
            execution: ExecutionState::Idle,
            attention: SeatAttention::None,
            current_task: Ok(None),
            current_run: Ok(None),
            route_label: Ok(Some(route.into())),
            last_activity: LastActivity::Unknown,
            usage: UsageTotals::empty(UsageSubject::Seat(seat)),
        }
    }

    #[test]
    fn seat_header_capitalizes_roles_and_drops_one_the_title_repeats() {
        assert_eq!(
            header_role("designer", "Plan the launch").as_deref(),
            Some("Designer")
        );
        assert_eq!(header_role("operator", "Lead").as_deref(), Some("Operator"));
        assert_eq!(header_role("designer", "Designer"), None);
        assert_eq!(header_role("Project lead", "project lead"), None);
    }

    #[test]
    fn seat_header_shows_the_model_not_the_internal_route_id() {
        assert_eq!(
            model_label(&seat_with_route("openai_siwc / test-model")),
            Some("test-model")
        );
        assert_eq!(
            model_label(&seat_with_route("test-model")),
            Some("test-model")
        );
    }
}
