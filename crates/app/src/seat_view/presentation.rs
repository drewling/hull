use gpui::{Context, Entity, Focusable, Window};

use crate::composer_pill::{
    Composer, ComposerEvent, ComposerRecoveryNotice, ComposerStatus, ModelChipState,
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
            Some(provider_settings_failure_message(error))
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
        return provider_settings_failure_message(error);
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

fn provider_settings_failure_message(error: &hull_runtime::ProviderError) -> String {
    let message = provider_error_message(error);
    if matches!(
        error,
        hull_runtime::ProviderError::Authentication
            | hull_runtime::ProviderError::MissingOAuthProfile
            | hull_runtime::ProviderError::CredentialStateUnavailable
            | hull_runtime::ProviderError::InvalidRequest
            | hull_runtime::ProviderError::Caused {
                kind: hull_runtime::FailureKind::Authentication
                    | hull_runtime::FailureKind::InvalidRequest,
                ..
            }
    ) {
        message
    } else {
        format!("{message} Check the provider in Settings.")
    }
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
                | hull_runtime::ProviderError::KeychainAccessDenied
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
                    .filter(|_| super::provider_recovery::ready(&self.data, model_picker))
                    .filter(|recovery| recovery.blocks_send || self.provider_recovery_busy)
                    .map(|recovery| recovery.message.clone())
            })
    }

    pub(super) fn sync_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_run_unknown = super::unknown_run_blocks_send(&self.current_run);
        let attachment = self
            .data
            .composer_attachments()
            .get(self.target.project, self.target.seat);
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
            .or(self.active_stop_error());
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
            initial_history_pending: self.transcript.read(cx).is_initial_hull_history_pending(),
            routine_selected: self.schedule_selected,
            show_open_folder: self.showing_open_folder(cx),
            glow: self.transcript.read(cx).composer_glow(),
            attachment_name: attachment
                .as_ref()
                .map(|attachment| attachment.display_name.clone()),
            attachment_busy: self.attachment_task.is_some(),
            attachment_error: self.attachment_error.clone(),
            attachment_error_retry: self.attachment_error_retry,
            model: picker.map_or_else(Default::default, |picker| picker.label()),
            model_chip_state: if self.first_run_owns_connect(cx) {
                ModelChipState::Hidden
            } else {
                picker.map_or(ModelChipState::Quiet, |picker| {
                    if provider_recovery_primary {
                        ModelChipState::Quiet
                    } else {
                        picker.chip_state()
                    }
                })
            },
            model_choices: picker.map_or_else(Default::default, |picker| picker.choices()),
            model_menu_open: picker.is_some_and(|picker| picker.open),
            model_menu: picker.map_or_else(Default::default, |picker| picker.menu.clone()),
            model_menu_status: picker.and_then(|picker| picker.menu_status()),
            recovery_notice,
            error_action: self.failed_sent_drafts.first().map(|_| {
                if self.editor.read(cx).value().is_empty() && attachment.is_none() {
                    "Edit and resend"
                } else {
                    "Copy message"
                }
            }),
            error,
            send_disabled_reason: if self.transcript.read(cx).is_hull_history_unresolved() {
                Some("Load Hull chat history before sending".to_owned())
            } else if let Some(reason) = self.schedule_block_reason() {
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
            stop_active: self.active_run().is_some(),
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
            ComposerEvent::AttachFile => self.select_attachment(cx),
            ComposerEvent::RemoveAttachment => self.remove_attachment(window, cx),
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
            ComposerEvent::Retry => self.restore_failed_draft(window, cx),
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
    fn restore_failed_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((failed, _)) = self.failed_sent_drafts.first() {
            if self.editor.read(cx).value().is_empty()
                && self
                    .data
                    .composer_attachments()
                    .get(self.target.project, self.target.seat)
                    .is_none()
            {
                let text = failed.text.clone();
                let attachment = failed.attachment.clone();
                self.schedule_selected = failed.schedule;
                self.attachment = attachment.clone();
                if let Some(attachment) = attachment {
                    self.data.composer_attachments().set(
                        self.target.project,
                        self.target.seat,
                        attachment,
                    );
                }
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
    pub(super) fn provider_recovery_blocks_send_now(&self, cx: &Context<Self>) -> bool {
        self.model_picker
            .as_ref()
            .is_none_or(|picker| super::provider_recovery::ready(&self.data, picker.read(cx)))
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
                inline: false,
            });
        }
        self.provider_recovery
            .as_ref()
            .filter(|recovery| {
                !(self.showing_first_run(cx)
                    && matches!(
                        self.data.provider_recovery_status(),
                        hull_runtime::ProviderRecoveryStatus::NoRoute
                    )
                    && recovery.actions == [super::provider_recovery::Action::OpenSettings])
            })
            .filter(|_| {
                self.model_picker.as_ref().is_none_or(|picker| {
                    super::provider_recovery::ready(&self.data, picker.read(cx))
                })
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
                inline: (!self.showing_open_folder(cx) || self.first_run_dismissed)
                    && matches!(
                        self.data.provider_recovery_status(),
                        hull_runtime::ProviderRecoveryStatus::NoRoute
                    )
                    && recovery.actions == [super::provider_recovery::Action::OpenSettings],
            })
    }
}
