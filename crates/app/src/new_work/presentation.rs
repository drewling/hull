use super::*;

impl NewWorkComposer {
    pub(super) fn presentation(&self) -> ComposerPresentation {
        let project = self
            .status
            .projects
            .iter()
            .find(|item| Some(item.id) == self.status.selected_project);
        let project_name = if self.status.projects_loaded && self.status.projects.is_empty() {
            "No project".to_owned()
        } else {
            project.map_or_else(
                || {
                    if self.status.selected_project.is_some() {
                        self.data.project_name().to_owned()
                    } else {
                        "Choose project".to_owned()
                    }
                },
                |item| item.name.clone(),
            )
        };
        let draft = self
            .status
            .selected_project
            .and_then(|project| self.drafts.get(&project))
            .cloned()
            .unwrap_or_default();
        let has_project = self.status.selected_project.is_some();
        let visible_validation = draft.visible_validation_reason(
            self.status.projects_loaded,
            has_project,
            self.submit_attempted,
        );
        let (recovery_notice, send_disabled_reason) = self
            .provider_recovery(draft.routine_intent)
            .map_or((None, None), |(notice, reason)| {
                (Some(notice), Some(reason))
            });
        let send_disabled_reason = send_disabled_reason.or_else(|| {
            draft
                .ask
                .trim()
                .is_empty()
                .then(|| "Write a task to start.".to_owned())
        });
        let error = self.error_message(visible_validation);

        ComposerPresentation {
            project_name,
            error,
            send_disabled_reason,
            recovery_notice,
            progress: self.status.progress.clone(),
        }
    }

    fn provider_recovery(
        &self,
        routine_selected: bool,
    ) -> Option<(ComposerRecoveryNotice, String)> {
        // Starting work checks the host default before selecting any existing seat.
        if routine_selected || self.status.roster_authority != RosterAuthority::Authoritative {
            return None;
        }
        let route = self.data.default_route_presentation();
        route.disabled_reason.as_ref()?;
        let (message, action, tooltip) = if route.provider_check_unavailable {
            (
                "Couldn't check your providers. Open Settings > Providers.",
                "Open Settings",
                "Open Settings to check providers",
            )
        } else if route.has_credential_metadata {
            (
                "No provider is selected for new work. Open Settings to reconnect a provider.",
                "Open Settings",
                "Choose a provider first",
            )
        } else {
            (
                "Connect a provider to start work.",
                "Connect",
                "Connect a provider first",
            )
        };
        Some((
            ComposerRecoveryNotice {
                message: message.to_owned(),
                action_label: action.to_owned(),
                actions: vec![action.to_owned()],
                busy: false,
            },
            tooltip.to_owned(),
        ))
    }

    pub(super) fn sync_pill(&mut self, cx: &mut Context<Self>) {
        let presentation = self.presentation();
        let selected_draft = self
            .status
            .selected_project
            .and_then(|project| self.drafts.get(&project));
        let routine_selected = selected_draft.is_some_and(|draft| draft.routine_intent);
        let status = PillStatus {
            input_label: "Describe the work".to_owned(),
            project: Some(presentation.project_name),
            routine_selected,
            recovery_notice: presentation.recovery_notice,
            error: presentation.error,
            notice: self.status.routine_notice.clone(),
            send_disabled_reason: presentation.send_disabled_reason,
            editor_disabled: self.status.submitting,
            progress: presentation.progress,
            sending: self.status.submitting,
            ..PillStatus::default()
        };
        self.pill.update(cx, |pill, cx| pill.set_status(status, cx));
    }
}

impl Render for NewWorkComposer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let theme = cx.hull_theme();
        self.sync_pill(cx);
        let header = self.pill.update(cx, |pill, cx| pill.title_row(window, cx));
        let pill = div().child(self.pill.clone());
        let pill = pill.capture_key_down(cx.listener(|this, event, window, cx| {
            this.handle_capture_key_down(event, window, cx);
        }));
        let focus_group = self.focus_group.clone();
        let close_focus = self.pill.read(cx).focus_handles().close.clone();
        let recovery_focus = self.presentation().recovery_notice.and_then(|notice| {
            (!notice.busy && !notice.actions.is_empty())
                .then(|| {
                    self.pill
                        .read(cx)
                        .focus_handles()
                        .recovery_actions
                        .first()
                        .cloned()
                })
                .flatten()
        });
        let editor_focus = self.editor.read(cx).focus_handle(cx);
        let viewport = window.viewport_size();
        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.overlay_scrim_strong)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .w(px(COMPOSER_MAX_WIDTH))
                    .max_w(viewport.width - px(spacing::XL))
                    .max_h(viewport.height - px(spacing::XL))
                    .flex()
                    .flex_col()
                    .min_h(px(spacing::NONE))
                    .p(px(spacing::SM))
                    .rounded(px(crate::theme::SURFACE_RADIUS))
                    .bg(theme.raised)
                    .track_focus(&self.focus_group)
                    .tab_group()
                    .tab_stop(false)
                    .capture_key_down(move |event, window, cx| {
                        if event.keystroke.key.eq_ignore_ascii_case("tab")
                            && close_focus.is_focused(window)
                        {
                            window.prevent_default();
                            if event.keystroke.modifiers.shift {
                                crate::focus_trap::cycle_focus_within(
                                    &focus_group,
                                    &close_focus,
                                    true,
                                    window,
                                    cx,
                                );
                            } else {
                                recovery_focus
                                    .as_ref()
                                    .unwrap_or(&editor_focus)
                                    .focus(window, cx);
                            }
                            cx.stop_propagation();
                        }
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx: &mut gpui::App| {
                        cx.stop_propagation();
                    })
                    .when_some(header, |this, header| {
                        this.child(
                            div()
                                .w_full()
                                .flex_shrink_0()
                                .mb(px(spacing::SM))
                                .child(header),
                        )
                    })
                    .child(
                        div()
                            .id("new-work-sheet-body")
                            .w_full()
                            .min_h(px(spacing::NONE))
                            .flex_1()
                            .overflow_y_scroll()
                            .child(pill),
                    ),
            )
            .into_any_element()
    }
}
