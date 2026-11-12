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
        let default_route = self.data.default_route_presentation();
        let seat_name = draft
            .seat
            .and_then(|seat| self.status.seats.iter().find(|item| item.seat == seat))
            .map_or_else(|| "Auto".to_owned(), |seat| seat.display_name.clone());
        let seat_label = format!("Seat · {seat_name}");
        let has_authoritatively_empty_roster = self.has_authoritatively_empty_roster();
        let send_disabled_reason = if !draft.routine_intent && has_authoritatively_empty_roster {
            // No existing seat can supply its saved route, so a new seat needs the host default.
            default_route.disabled_reason.clone()
        } else {
            None
        };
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
            seat_label,
            error,
            send_disabled_reason,
            progress: self.status.progress.clone(),
        }
    }

    fn sync_pill(&mut self, cx: &mut Context<Self>) {
        let seat = self.model_picker_seat();
        let preview_seat_name = seat
            .as_ref()
            .and_then(|selected| self.status.seats.iter().find(|item| &item.seat == selected))
            .map(|item| item.display_name.clone());
        let data = self.data.for_project(
            self.status.selected_project.unwrap_or(self.data.project()),
            self.data.project_name(),
        );
        self.model_picker
            .update(cx, |picker, cx| picker.set_target(data, seat, cx));
        let presentation = self.presentation();
        let model_picker = self.model_picker.read(cx);
        let model_chip_state = model_picker.chip_state();
        let selected_draft = self
            .status
            .selected_project
            .and_then(|project| self.drafts.get(&project));
        let explicit_seat_selected = selected_draft
            .and_then(|draft| draft.seat)
            .is_some_and(|seat| self.status.seats.iter().any(|item| item.seat == seat));
        let model_status = model_status(
            model_picker,
            (!explicit_seat_selected)
                .then_some(preview_seat_name.as_deref())
                .flatten(),
            preview_seat_name.as_deref(),
        );
        let routine_selected = selected_draft.is_some_and(|draft| draft.routine_intent);
        let status = PillStatus {
            input_label: "Describe the work".to_owned(),
            project: Some(presentation.project_name),
            seat: Some(presentation.seat_label),
            routine_selected,
            model: model_picker.label(),
            model_chip_state,
            model_status_quiet: model_chip_state == ModelChipState::Unavailable
                && !explicit_seat_selected,
            model_status,
            model_choices: model_picker.choices(),
            model_menu_open: model_picker.open,
            model_menu: model_picker.menu.clone(),
            model_menu_status: model_picker
                .error
                .clone()
                .or_else(|| model_picker.status.clone())
                .or_else(|| model_picker.credential_notice.clone()),
            error: model_picker.error.clone().or(presentation.error),
            notice: self.status.routine_notice.clone(),
            send_disabled_reason: self.send_disabled_reason(
                model_picker,
                model_chip_state,
                selected_draft,
                presentation.send_disabled_reason,
            ),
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
                cx.listener(|this, _, window, cx| {
                    this.close(window, cx);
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
                    .track_focus(&self.focus_group)
                    .tab_group()
                    .tab_stop(false)
                    .capture_key_down(move |event, window, cx| {
                        if event.keystroke.key.eq_ignore_ascii_case("tab")
                            && close_focus.is_focused(window)
                        {
                            window.prevent_default();
                            crate::focus_trap::cycle_focus_within(
                                &focus_group,
                                &close_focus,
                                event.keystroke.modifiers.shift,
                                window,
                                cx,
                            );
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
