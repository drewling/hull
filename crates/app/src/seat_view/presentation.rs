use gpui::{Context, Entity, Focusable, Window, px};

use crate::composer_pill::{
    Composer, ComposerErrorAction, ComposerEvent, ComposerRecoveryNotice, ComposerStatus,
    ModelChipState,
};

use super::SeatView;

pub(super) fn turn_failure_message(
    result: &Result<
        Result<hull_core::RunState, hull_runtime::RuntimeError>,
        tokio::sync::oneshot::error::RecvError,
    >,
) -> Option<String> {
    match result {
        Ok(Err(hull_runtime::RuntimeError::Provider(error))) => {
            Some(provider_failure_message(error))
        }
        Ok(Err(
            error @ (hull_runtime::RuntimeError::ProviderConfigurationUnavailable
            | hull_runtime::RuntimeError::SeatModelRouteUnavailable
            | hull_runtime::RuntimeError::UnknownRoute
            | hull_runtime::RuntimeError::InvalidRouteSet),
        )) => Some(pre_dispatch_route_failure_message(error)),
        Ok(Err(hull_runtime::RuntimeError::ProviderRoutePreflight(error))) => {
            Some(provider_error_message(error))
        }
        Ok(Err(hull_runtime::RuntimeError::SavedPlanRefreshFailed(_))) => Some(
            "The saved work plan could not be read before provider dispatch. Refresh it before trying again."
                .to_owned(),
        ),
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
fn provider_failure_message(error: &hull_runtime::ProviderError) -> String {
    if provider_setup_error(error) {
        return provider_error_message(error);
    }
    if matches!(
        error,
        hull_runtime::ProviderError::Transient
            | hull_runtime::ProviderError::Caused {
                kind: hull_runtime::FailureKind::Transient,
                ..
            }
    ) {
        return "Provider error: The response stream ended unexpectedly before all output was received. Check the transcript before sending again.".to_owned();
    }
    if matches!(
        error.failure_kind(),
        hull_runtime::FailureKind::RateLimited
            | hull_runtime::FailureKind::InvalidRequest
            | hull_runtime::FailureKind::ContextWindowExceeded
            | hull_runtime::FailureKind::UnsupportedCapability
    ) {
        return error.to_string();
    }
    format!(
        "{} Check the transcript before sending again.",
        provider_error_message(error)
    )
}

fn provider_error_message(error: &hull_runtime::ProviderError) -> String {
    let message = error.to_string();
    let message = message.trim_end();
    let punctuation = if matches!(message.chars().next_back(), Some('.' | '!' | '?')) {
        ""
    } else {
        "."
    };
    format!("Provider error: {message}{punctuation}")
}

fn pre_dispatch_route_failure_message(error: &hull_runtime::RuntimeError) -> String {
    if matches!(
        error,
        hull_runtime::RuntimeError::ProviderConfigurationUnavailable
    ) {
        error.to_string()
    } else {
        format!("{error} Check the provider in Settings.")
    }
}

fn provider_setup_error(error: &hull_runtime::ProviderError) -> bool {
    error.failure_kind() == hull_runtime::FailureKind::Authentication
        || matches!(
            error,
            hull_runtime::ProviderError::CredentialStateUnavailable
                | hull_runtime::ProviderError::HttpResponse { status: 402, .. }
        )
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
    ) -> bool {
        if self.composer_sending || self.dictation_active(cx) {
            self.composer_notice =
                Some("Finish the current composer action before inserting a command.".to_owned());
            cx.notify();
            return false;
        }
        let existing = self.editor.read(cx).value().to_string();
        let prefix = if existing.is_empty() {
            format!("{command} ")
        } else {
            format!("{command}\n")
        };
        let end = prefix.len() + existing.len();
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(0..0, cx);
            editor.insert(prefix, window, cx);
            editor.set_selected_range(end..end, cx);
        });
        if !existing.is_empty() {
            self.composer_notice = Some(
                "Command inserted before your existing draft. Review before sending.".to_owned(),
            );
        }
        self.focus_composer(window, cx);
        cx.notify();
        true
    }
}

impl SeatView {
    fn can_retry_draft_save(&self, cx: &Context<Self>) -> bool {
        self.composer_error.as_deref() == Some(super::DRAFT_SAVE_ERROR)
            && self.failed_sent_drafts.is_empty()
            && self.latest_submitted_run.is_none()
            && !self.composer_sending
            && !self.dictation_active(cx)
    }

    fn active_stop_error(&self) -> Option<String> {
        self.stop_error
            .as_ref()
            .filter(|(target, run, _)| *target == self.target && Some(*run) == self.active_run())
            .map(|(_, _, message)| message.clone())
    }

    /// The open model menu's one status line, shown as a toast while the menu is open.
    fn sync_model_status_toast(&mut self, window: &Window, cx: &mut Context<Self>) {
        let next = self
            .model_picker
            .as_ref()
            .map(|picker| picker.read(cx))
            .filter(|picker| picker.open)
            .and_then(|picker| picker.menu_status());
        if next == self.model_status_toast {
            return;
        }
        self.model_status_toast = next.clone();
        cx.defer_in(window, move |view, window, cx| {
            use crate::toast_stack::{Notice, ToastWindowExt as _};
            let key = ("model-menu-status", cx.entity_id());
            if view.model_status_toast != next {
                return;
            }
            let Some((message, error)) = next else {
                window.remove_toast1::<Notice>(key, cx);
                return;
            };
            let notice = if error {
                Notice::error()
            } else {
                Notice::default()
            };
            window.push_toast(notice.id1::<Notice>(key).message(message), cx);
        });
    }

    pub(super) fn sync_composer(
        &mut self,
        welcome: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let attachments = self
            .data
            .composer_attachments()
            .get(self.target.project, self.target.seat);
        if let Some(picker) = &self.model_picker {
            let data =
                crate::runtime_data::RuntimeModelData::new(self.data.clone(), self.target.project);
            picker.update(cx, |picker, cx| {
                picker.set_target(data, Some(self.target.seat), window, cx)
            });
        }
        self.sync_provider_recovery_toast(window, cx);
        self.sync_model_status_toast(window, cx);
        let recovery_notice = self.recovery_notice(window, cx);
        let has_recovery_notice =
            self.provider_recovery.is_some() && self.provider_feedback_visible(cx);
        let provider_recovery_primary = self.provider_recovery_blocks_send_now(cx);
        self.sync_send_blocked_placeholder(window, cx);
        let picker = self.model_picker.as_ref().map(|picker| picker.read(cx));
        let initial_route = self
            .active_run()
            .and_then(|run| self.data.runtime.active_run_initial_route(run));
        let pending_model = picker.is_some_and(|picker| {
            picker.chip_state() == ModelChipState::Ready
                && initial_route
                    .as_ref()
                    .zip(picker.selected_route_id())
                    .is_some_and(|(initial, selected)| initial != selected)
        });
        let error = self
            .failed_sent_drafts
            .first()
            .map(|(_, error)| error.clone())
            .or_else(|| self.composer_error.as_deref().map(str::to_owned))
            .or(self.active_stop_error());
        let notice = self
            .schedule_block_reason()
            .map(str::to_owned)
            .or_else(|| self.composer_notice.clone())
            .or_else(|| {
                (pending_model || (error.is_none() && !has_recovery_notice))
                    .then(|| picker.and_then(|picker| picker.notice(pending_model)))
                    .flatten()
            });
        let error_action_identity = if let Some((draft, _)) = self.failed_sent_drafts.first() {
            Some(
                if self.can_restore_failed_draft(!attachments.is_empty(), cx) {
                    ComposerErrorAction::Edit(draft.run)
                } else {
                    ComposerErrorAction::Copy(draft.run)
                },
            )
        } else {
            self.composer_error
                .as_ref()
                .filter(|_| self.can_retry_draft_save(cx))
                .cloned()
                .map(ComposerErrorAction::SaveDraft)
        };
        let show_open_folder = self.showing_open_folder(cx);
        let effort_levels = self.effort_levels(cx);
        let status = ComposerStatus {
            input_label: format!("Message {}", self.seat_name()),
            initial_history_pending: self.transcript.read(cx).is_initial_hull_history_pending(),
            routine_selected: self.schedule_selected,
            show_open_folder,
            glow: self.transcript.read(cx).composer_glow(),
            attachments,
            context: self
                .follow_up
                .as_ref()
                .map(|follow_up| format!("Result: {}", follow_up.title)),
            attachment_busy: self.attachment_task.is_some(),
            model: picker.map_or_else(String::new, |picker| {
                let label = picker.label();
                if pending_model {
                    format!("Next: {label}")
                } else {
                    label
                }
            }),
            model_provider: picker.and_then(crate::model_picker::ModelPicker::configured_provider),
            model_chip_state: if provider_recovery_primary && show_open_folder {
                ModelChipState::Hidden
            } else {
                picker.map_or(ModelChipState::Quiet, |picker| picker.chip_state())
            },
            model_choices: picker.map_or_else(Default::default, |picker| picker.choices()),
            model_menu_open: picker.is_some_and(|picker| picker.open),
            compact_model_menu: !welcome
                && window.viewport_size().height
                    <= px(crate::shell::TITLEBAR_HEIGHT
                        + crate::toast_stack::COMPACT_SHELF_MAX_HEIGHT),
            model_menu: picker.map_or_else(Default::default, |picker| picker.menu.clone()),
            recovery_notice,
            error_action: error_action_identity.as_ref().map(|action| match action {
                ComposerErrorAction::SaveDraft(_) => "Retry",
                ComposerErrorAction::Edit(_) => "Edit",
                ComposerErrorAction::Copy(_) => "Copy message",
            }),
            error_action_identity,
            error,
            send_disabled_reason: self.send_blocker(cx).map(|blocker| match blocker {
                super::send::SendBlocker::ComposerError(reason)
                | super::send::SendBlocker::Silent(reason) => reason.to_owned(),
            }),
            // While the existing run holds a submitted follow-up, keep the editor available
            // for a newer draft. Submission remains disabled until the follow-up is admitted.
            editor_disabled: self.composer_sending && self.active_run().is_none(),
            host_unavailable: false,
            notice,
            sending: self.composer_sending,
            stop_active: self.active_run().is_some(),
            stop_disabled: self.stop_requested_for.is_some(),
            context_usage: (self.target.project.is_none()
                && self.target.seat == self.data.hull_seat_id())
            .then_some(self.context_usage),
            effort: self.route_effort(cx).filter(|_| !effort_levels.is_empty()),
            effort_levels,
            effort_saving: self.effort_task.is_some(),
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
            ComposerEvent::AttachFile => self.select_attachment(window, cx),
            ComposerEvent::Paste(item) => self.paste_attachments(item, window, cx),
            ComposerEvent::RemoveAttachment(attachment) => {
                self.remove_attachment(attachment, window, cx);
            }
            ComposerEvent::RemoveContext => {
                self.follow_up = None;
                self.focus_composer(window, cx);
                cx.notify();
            }
            ComposerEvent::RoutineIntent(selected)
                if self.project_lead == Some(true)
                    || (!selected
                        && self.project_lead == Some(false)
                        && self.schedule_selected) =>
            {
                self.schedule_selected = *selected;
                self.data.composer_attachments().set_schedule(
                    self.target.project,
                    self.target.seat,
                    *selected,
                );
                let text = self.editor.read(cx).value().to_string();
                self.persist_draft(&text, cx);
                let lead = self.project_lead == Some(true);
                self.composer.update(cx, |composer, cx| {
                    composer.set_schedule_available(lead, false, cx)
                });
                cx.notify();
            }
            ComposerEvent::OpenFolder => cx.emit(super::SeatViewEvent::OpenFolder),
            ComposerEvent::ErrorAction(action) => {
                let shown_run = self.failed_sent_drafts.first().map(|(draft, _)| draft.run);
                let has_attachment = !self
                    .data
                    .composer_attachments()
                    .get(self.target.project, self.target.seat)
                    .is_empty();
                match action {
                    ComposerErrorAction::Edit(run)
                        if shown_run == Some(*run)
                            && self.can_restore_failed_draft(has_attachment, cx) =>
                    {
                        self.restore_failed_draft(window, cx);
                    }
                    ComposerErrorAction::Copy(run)
                        if shown_run == Some(*run)
                            && !self.can_restore_failed_draft(has_attachment, cx) =>
                    {
                        self.restore_failed_draft(window, cx);
                    }
                    ComposerErrorAction::SaveDraft(error)
                        if self
                            .composer_error
                            .as_ref()
                            .is_some_and(|current| std::sync::Arc::ptr_eq(current, error))
                            && self.can_retry_draft_save(cx) =>
                    {
                        let text = self.editor.read(cx).value().clone();
                        if self.persist_draft(text.as_str(), cx) {
                            self.composer_error = None;
                            self.focus_composer(window, cx);
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            }
            ComposerEvent::ModelMenuOpen(open) => {
                if let Some(picker) = &self.model_picker {
                    picker.update(cx, |picker, cx| picker.set_open(*open, cx));
                    if *open {
                        self.composer.update(cx, |composer, cx| {
                            composer.ensure_model_menu(window, cx);
                        });
                    }
                }
            }
            ComposerEvent::ModelChanged(target) => {
                self.clear_effort_retry(window, cx);
                if let Some(picker) = &self.model_picker {
                    picker.update(cx, |picker, cx| picker.select(target.clone(), window, cx));
                }
            }
            ComposerEvent::EffortChanged(route, effort) => {
                self.save_effort(route.clone(), effort.clone(), window, cx);
            }
            ComposerEvent::Stop => {
                if let Some(run) = self.active_run() {
                    self.stop_run(self.target, run, cx);
                }
            }
            ComposerEvent::RecoveryAction(index, identity)
                if self.recovery_notice(window, cx).is_some_and(|notice| {
                    !notice.busy && std::rc::Rc::ptr_eq(&notice.identity, identity)
                }) =>
            {
                let restore_focus = self.composer.read(cx).recovery_action_focused(window);
                self.run_recovery_action(*index, restore_focus, window, cx);
            }
            _ => {}
        }
    }
}

impl SeatView {
    fn can_restore_failed_draft(&self, has_attachment: bool, cx: &Context<Self>) -> bool {
        !has_attachment
            && self.attachment_task.is_none()
            && !self.composer_sending
            && !self.dictation_active(cx)
            && self.editor.read(cx).value().is_empty()
    }

    fn restore_failed_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((failed, _)) = self.failed_sent_drafts.first() {
            let has_attachment = !self
                .data
                .composer_attachments()
                .get(self.target.project, self.target.seat)
                .is_empty();
            if self.can_restore_failed_draft(has_attachment, cx) {
                let content = failed.content.clone();
                let text = content.text().to_string();
                let attachments = failed.attachments.clone();
                self.latest_submitted_run = None;
                self.schedule_selected = failed.schedule;
                self.data.composer_attachments().add(
                    self.target.project,
                    self.target.seat,
                    attachments,
                    self.schedule_selected,
                );
                self.restoring_draft = Some(text.clone());
                self.editor
                    .update(cx, |editor, cx| editor.set_value(content, window, cx));
                self.persist_draft(&text, cx);
                self.failed_sent_drafts.remove(0);
                let shown = self.failed_sent_drafts.first().map(|(draft, _)| draft.run);
                self.transcript.update(cx, |transcript, cx| {
                    transcript.live_failure = shown;
                    cx.notify();
                });
                self.focus_composer(window, cx);
            } else {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                    failed.content.text().to_string(),
                ));
            }
            cx.notify();
        }
    }

    /// Typing stays possible so drafts keep saving, but the placeholder says what to do first.
    fn sync_send_blocked_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let send_blocked = self.provider_recovery_blocks_send_now(cx);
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
    pub(super) fn provider_recovery_blocks_send_now(&self, cx: &Context<Self>) -> bool {
        self.model_picker
            .as_ref()
            .is_none_or(|picker| super::provider_recovery::ready(&self.data, picker.read(cx)))
            && self
                .provider_recovery
                .as_ref()
                .is_some_and(|recovery| recovery.blocks_send || self.provider_recovery_busy)
    }

    pub(super) fn provider_feedback_visible(&self, cx: &Context<Self>) -> bool {
        self.model_picker
            .as_ref()
            .is_none_or(|picker| super::provider_recovery::ready(&self.data, picker.read(cx)))
    }

    fn recovery_notice(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<ComposerRecoveryNotice> {
        self.provider_recovery
            .as_ref()
            .filter(|feedback| {
                feedback.actions == [super::provider_recovery::Action::ConnectNoRoute]
                    && self.provider_feedback_visible(cx)
            })
            .map(|recovery| ComposerRecoveryNotice {
                identity: self.provider_recovery_id.clone(),
                welcome: true,
                card: (
                    "Connect a provider".to_owned(),
                    "Set up a provider to start chatting.".to_owned(),
                ),
                message: recovery.message.clone(),
                action_label: if self.provider_recovery_busy {
                    "Working…".to_owned()
                } else {
                    recovery.action_label.clone()
                },
                actions: vec![recovery.action_label.clone()],
                busy: self.provider_recovery_busy,
                inline: true,
            })
            .or_else(|| self.expired_provider_recovery(window, cx))
    }
}
