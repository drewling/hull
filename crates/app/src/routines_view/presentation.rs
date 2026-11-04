use super::*;
use crate::components::{empty_state_note, page_title};

impl RoutinesView {
    fn render_rows(&self, compact: bool, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut rows = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(theme.border)
            .rounded_none();
        let row_count = self.state.rows.len();
        for (index, routine) in self.state.rows.iter().enumerate() {
            let last_run = self.state.last_runs.get(&routine.id).copied().flatten();
            let detail = self.declared_result.as_ref().filter(|detail| {
                detail.selection == self.selection
                    && detail.routine == routine.id
                    && Some(detail.last_run) == last_run
            });
            rows = rows.child(self.render_row(
                routine,
                detail,
                index + 1 < row_count,
                compact,
                theme,
                cx,
            ));
        }
        rows.mr(px(spacing::XS))
    }

    fn render_row(
        &self,
        routine: &RoutineDefinition,
        detail: Option<&DeclaredResultDetail>,
        has_bottom_border: bool,
        compact: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let last_run = self.state.last_runs.get(&routine.id).copied().flatten();
        let schedule_label = recurrence_label(&routine.recurrence);
        let seat = self
            .seat_names
            .get(&routine.target)
            .cloned()
            .unwrap_or_else(|| "Seat removed".to_owned());
        let title = div()
            .min_w_0()
            .flex_1()
            .max_w(px(ROUTINE_TITLE_MAX_WIDTH))
            .truncate()
            .font_weight(gpui::FontWeight::MEDIUM)
            .when(!routine.enabled, |title| title.text_color(theme.text_muted))
            .child(routine.work.outcome.clone())
            .into_any_element();
        let schedule =
            render_schedule_and_seat(schedule_label, seat, routine.id, theme).into_any_element();
        let status = h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(spacing::ICON_GAP))
            .child(
                div()
                    .size(px(STATUS_DOT_SIZE))
                    .rounded_full()
                    .bg(if routine.enabled {
                        theme.status_running
                    } else {
                        theme.text_faint
                    }),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(if routine.enabled { "Active" } else { "Paused" }),
            )
            .into_any_element();
        let next = self.render_next_run_cell(routine, theme, cx);
        let result_last_run = last_run;
        let queued = accepted_run_is_queued(
            self.accepted_runs.get(&routine.id).copied(),
            self.selection,
            routine.id,
            last_run,
        );
        let command_busy = self.commands_blocked();
        let run_now_blocked_reason = run_now_blocked_reason(command_busy, queued);
        let one_off = matches!(routine.recurrence, hull_core::Recurrence::OneOff { .. });
        let last_run = render_last_run(last_run, routine.id, compact, queued, one_off, theme)
            .into_any_element();
        let expanded = detail.is_some();
        let actions = Self::render_routine_actions(
            routine,
            result_last_run,
            expanded,
            run_now_blocked_reason,
            command_busy,
            cx,
        )
        .into_any_element();
        let content = if compact {
            compact_routine_row_content(title, schedule, status, next, last_run, actions)
        } else {
            wide_routine_row_content(title, schedule, status, next, last_run, actions)
        };
        let row = crate::hull_row::HullRow::new(format!("routine-row-{}", routine.id), theme)
            .focusable()
            .w_full()
            .min_w_0()
            .items_center()
            .px(px(if compact { spacing::SM } else { spacing::MD }))
            .py(px(spacing::SM));
        let mut item = div()
            .w_full()
            .flex()
            .flex_col()
            .when(has_bottom_border, |item| {
                item.border_b_1().border_color(theme.border)
            })
            .child(row.child(content));
        if let Some(detail) = detail {
            item = item.child(self.render_declared_result_detail(routine.id, detail, theme, cx));
        }
        item
    }

    fn render_next_run_cell(
        &self,
        routine: &RoutineDefinition,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let preview = self.state.previews.get(&routine.id);
        let already_ran = self
            .state
            .last_runs
            .get(&routine.id)
            .is_some_and(Option::is_some);
        if matches!(routine.recurrence, hull_core::Recurrence::OneOff { .. }) && already_ran {
            return div().into_any_element();
        }
        let next = next_run_label(routine, preview);
        let next_tooltip = next_run_tooltip(routine, preview);
        if routine.enabled {
            let routine_id = routine.id;
            let label = div()
                .id(format!("routine-next-{}", routine.id))
                .flex_1()
                .min_w_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .truncate()
                .child(next)
                .when_some(next_tooltip, |element, reason| {
                    element
                        .tooltip(move |window, cx| Tooltip::new(reason.clone()).build(window, cx))
                })
                .into_any_element();
            h_flex()
                .max_w(px(ROUTINE_NEXT_RUN_WIDTH))
                .flex_shrink_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(label)
                .when(matches!(preview, Some(Err(_))), |cell| {
                    cell.child(
                        Button::new(format!("routine-preview-retry-{routine_id}"))
                            .icon(IconName::RefreshCw)
                            .small()
                            .ghost()
                            .tooltip("Retry next-run preview")
                            .accessibility_label("Retry next-run preview")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.retry_preview(routine_id, cx);
                            })),
                    )
                })
                .into_any_element()
        } else {
            div().flex_shrink_0().into_any_element()
        }
    }

    fn render_declared_result_detail(
        &self,
        routine: RoutineId,
        detail: &DeclaredResultDetail,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let uncertain = detail.last_run.state == hull_runtime::RoutineLastRunState::Uncertain;
        let body = self.render_declared_result_body(routine, detail, uncertain, theme, cx);
        div()
            .id(format!("routine-result-detail-{routine}"))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .bg(theme.surface)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child("Result"),
                    )
                    .when(uncertain, |header| {
                        header.child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.status_waiting)
                                .child("Outcome uncertain"),
                        )
                    }),
            )
            .child(body)
    }

    fn render_declared_result_body(
        &self,
        routine: RoutineId,
        detail: &DeclaredResultDetail,
        uncertain: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let last_run = detail.last_run;
        match &detail.load {
            DeclaredResultLoad::Loading => div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Loading result…")
                .into_any_element(),
            DeclaredResultLoad::Loaded(Err(_)) => div()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Couldn't load result."),
                )
                .child(
                    Button::new(format!("routine-result-retry-{routine}"))
                        .label("Retry")
                        .small()
                        .ghost()
                        .accessibility_label("Retry declared result")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.retry_declared_result(routine, last_run, cx);
                        })),
                )
                .into_any_element(),
            DeclaredResultLoad::Loaded(Ok(snapshot)) => {
                let completion = snapshot.completion.as_ref().map(|completion| {
                    (
                        completion.result.as_str(),
                        completion.source_item,
                        completion.source_run,
                    )
                });
                match declared_result_value(
                    self.selection.project(),
                    routine,
                    detail.last_run,
                    snapshot.scope.project(),
                    snapshot.task,
                    completion,
                ) {
                    DeclaredResultValue::Text(result) => {
                        let result = div()
                            .text_size(px(BODY_SIZE))
                            .text_color(theme.text)
                            .child(result);
                        if uncertain {
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(spacing::XS))
                                .child(
                                    div()
                                        .text_size(px(META_SIZE))
                                        .text_color(theme.text_muted)
                                        .child(
                                            "Run may be unfinished. This is the declared result.",
                                        ),
                                )
                                .child(result)
                                .into_any_element()
                        } else {
                            result.into_any_element()
                        }
                    }
                    DeclaredResultValue::NoDeclaration => {
                        empty_state_note("No declared result for this run.", theme)
                            .into_any_element()
                    }
                    DeclaredResultValue::DifferentSource | DeclaredResultValue::BindingMismatch => {
                        empty_state_note("No result is linked to this run.", theme)
                            .into_any_element()
                    }
                }
            }
        }
    }

    fn render_routine_actions(
        routine: &RoutineDefinition,
        last_run: Option<hull_runtime::RoutineLastRun>,
        expanded: bool,
        run_now_blocked_reason: Option<&'static str>,
        command_busy: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let routine_for_pause = routine.clone();
        let routine_for_delete = routine.clone();
        let routine_for_edit = routine.clone();
        let routine_for_run = routine.clone();
        let routine_id = routine.id;
        let pause_handler = Rc::new(
            cx.listener(move |this, _, _, cx| this.pause_or_resume(&routine_for_pause, cx)),
        );
        let edit_handler = Rc::new(cx.listener(move |this, _, window, cx| {
            this.open_editor(Some(&routine_for_edit), window, cx);
        }));
        let delete_handler = Rc::new(cx.listener(move |this, _, _, cx| {
            this.confirm_delete = Some(routine_for_delete.clone());
            cx.notify();
        }));
        let enabled = routine.enabled;
        h_flex()
            .items_center()
            .justify_end()
            .gap(px(spacing::XS))
            .child(
                Button::new(format!("routine-result-{routine_id}"))
                    .label("Result")
                    .small()
                    .h(px(CONTROL_HEIGHT_SM))
                    .ghost()
                    .disabled(last_run.is_none())
                    .toggled(expanded)
                    .accessibility_label(if expanded {
                        "Hide declared result"
                    } else {
                        "Show declared result"
                    })
                    .when(last_run.is_none(), |button| {
                        button.tooltip("No completed routine run yet")
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_declared_result(routine_id, last_run, cx);
                    })),
            )
            .child(
                Button::new(format!("routine-run-{}", routine.id))
                    .label("Run now")
                    .small()
                    .h(px(CONTROL_HEIGHT_SM))
                    .secondary()
                    .disabled(run_now_blocked_reason.is_some())
                    .when_some(run_now_blocked_reason, |button, reason| {
                        button.tooltip(reason)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_now(&routine_for_run, cx);
                    })),
            )
            .child(
                Button::new(format!("routine-actions-{}", routine.id))
                    .icon(IconName::Ellipsis)
                    .small()
                    .h(px(CONTROL_HEIGHT_SM))
                    .outline()
                    .disabled(command_busy)
                    .tooltip("Routine actions")
                    .accessibility_label("Routine actions")
                    .dropdown_menu(move |menu, _, _| {
                        menu.item(PopupMenuItem::new("Edit").on_click({
                            let handler = Rc::clone(&edit_handler);
                            move |event, window, app| handler(event, window, app)
                        }))
                        .item(
                            PopupMenuItem::new(if enabled { "Pause" } else { "Resume" }).on_click(
                                {
                                    let handler = Rc::clone(&pause_handler);
                                    move |event, window, app| handler(event, window, app)
                                },
                            ),
                        )
                        .item(PopupMenuItem::new("Delete").on_click({
                            let handler = Rc::clone(&delete_handler);
                            move |event, window, app| handler(event, window, app)
                        }))
                    }),
            )
    }

    fn render_content(
        &self,
        compact: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut content = div().flex().flex_col().w_full().gap(px(spacing::MD));
        if self.state.loading && self.state.rows.is_empty() {
            content = content.child(loading_state("Loading routines…", theme));
        } else if self.state.error && self.state.rows.is_empty() {
            content = content.child(error_state(
                "routines-retry",
                "Couldn't load routines.",
                self.state.loading,
                cx.listener(|this, _, _, cx| this.reload(cx)),
                theme,
            ));
        } else if self.state.rows.is_empty() {
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(spacing::SM))
                    .child(empty_state(
                        IconName::Calendar,
                        "No routines yet",
                        "Schedule work to run on its own, like a daily review.",
                        theme,
                    ))
                    .child(
                        Button::new("routines-new-empty")
                            .label("New routine")
                            .primary()
                            .disabled(self.commands_blocked())
                            .debug_selector(|| "routines-new-empty".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_editor(None, window, cx);
                            })),
                    ),
            );
        } else {
            content = content.child(self.render_rows(compact, theme, cx));
        }
        if let Some(notice) = self.revision_conflict {
            content = content.child(Self::render_revision_conflict_notice(notice, theme, cx));
        } else if let Some(error) = self.mutation_error {
            content = content.child(error_state(
                "routine-mutation-retry",
                error,
                self.mutation_busy
                    || (self.pending_command.is_none() && self.pending_author.is_none()),
                cx.listener(|this, _, _, cx| this.retry_command(cx)),
                theme,
            ));
        } else if self.mutation_busy {
            content = content.child(loading_state("Saving routine…", theme));
        }
        content.into_any_element()
    }

    fn render_revision_conflict_notice(
        notice: super::RevisionConflictNotice,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (message, color) = match notice.stage {
            super::RevisionConflictStage::Refreshing => (
                "This routine changed elsewhere. Refreshing the current version…",
                theme.text_muted,
            ),
            super::RevisionConflictStage::Refreshed => {
                if notice.edited_routine.is_some() && notice.edit_rebased {
                    (
                        "This routine changed elsewhere. Your draft is preserved on the current version. Review it before saving.",
                        theme.text_muted,
                    )
                } else if notice.edited_routine.is_some() {
                    (
                        "This routine changed elsewhere. Your draft is preserved, but its current version is not on this page. Locate the current routine before saving.",
                        theme.status_error,
                    )
                } else {
                    (
                        "This routine changed elsewhere. The list is up to date. Review its current version before trying again.",
                        theme.text_muted,
                    )
                }
            }
            super::RevisionConflictStage::RefreshFailed => (
                "This routine changed elsewhere, and the list could not be refreshed. Refresh before trying again.",
                theme.status_error,
            ),
        };
        let mut notice_row = h_flex()
            .w_full()
            .items_center()
            .gap(px(spacing::SM))
            .child(div().flex_1().text_color(color).child(message));
        match notice.stage {
            super::RevisionConflictStage::Refreshing => {}
            super::RevisionConflictStage::RefreshFailed => {
                notice_row = notice_row.child(
                    Button::new("routine-conflict-refresh")
                        .label("Refresh list")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.retry_conflict_refresh(cx))),
                );
            }
            super::RevisionConflictStage::Refreshed => {
                if notice.edited_routine.is_some() {
                    notice_row = notice_row.child(
                        Button::new("routine-conflict-review-draft")
                            .label("Review draft")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.review_conflict_draft(window, cx);
                            })),
                    );
                }
                notice_row = notice_row.child(
                    Button::new("routine-conflict-dismiss")
                        .label(if notice.edited_routine.is_some() {
                            "Discard draft"
                        } else {
                            "Dismiss"
                        })
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_conflict_notice(cx))),
                );
            }
        }
        notice_row.into_any_element()
    }

    fn render_editor(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        if !self.editor_open {
            return div().into_any_element();
        }
        let target_name = self
            .selected_target
            .and_then(|id| self.seat_names.get(&id))
            .map_or("No seat available", String::as_str);
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0000_0033))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.handle_editor_key_down(event, window, cx);
            }))
            .child(
                div()
                    .key_context("RoutineEditor")
                    .track_focus(&self.editor_focus)
                    .tab_group()
                    .tab_stop(false)
                    .w_full()
                    .max_w(px(ROUTINES_EDITOR_MAX_WIDTH))
                    .mx(px(spacing::LG))
                    .p(px(spacing::LG))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::SM))
                    .rounded(px(SURFACE_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .shadow_lg()
                    .child(
                        div()
                            .text_size(px(TITLE_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(if self.editing.is_some() {
                                "Edit routine"
                            } else {
                                "New routine"
                            }),
                    )
                    .child(self.render_editor_fields(target_name, theme, cx))
                    .when_some(self.editor_error, |panel, error| {
                        panel.child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.status_error)
                                .child(error),
                        )
                    })
                    .child(self.render_editor_actions(cx)),
            )
            .into_any_element()
    }

    fn render_delete_confirmation(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(routine) = self.confirm_delete.as_ref() else {
            return div().into_any_element();
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0000_0033))
            .child(
                div()
                    .w_full()
                    .max_w(px(DIALOG_WIDTH))
                    .mx(px(spacing::LG))
                    .p(px(spacing::LG))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::MD))
                    .rounded(px(SURFACE_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .shadow_lg()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Delete routine?"),
                    )
                    .child(
                        div()
                            .text_size(px(BODY_SIZE))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "\"{}\" will be removed from this project.",
                                routine.work.outcome
                            )),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(spacing::XS))
                            .child(
                                Button::new("routine-delete-cancel")
                                    .label("Cancel")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_delete = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("routine-delete-confirm")
                                    .label("Delete")
                                    .small()
                                    .danger()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_delete(cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_editor_fields(
        &self,
        target_name: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Name"),
            )
            .child(Input::new(&self.outcome_input).w_full())
            .when(self.editing.is_none(), |panel| {
                panel
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Work instruction"),
                    )
                    .child(Textarea::new(&self.instruction_input).w_full().h(px(96.)))
            })
            .child(self.render_editor_schedule(theme, cx))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Seat"),
                    )
                    .child(
                        Button::new("routine-target")
                            .label(target_name.to_owned())
                            .small()
                            .outline()
                            .disabled(self.seat_names.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.cycle_target(cx))),
                    ),
            )
    }

    fn render_editor_schedule(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let recurrence = self.editing.as_ref().map(|item| &item.recurrence);
        let frequency_changed = self.frequency_change == super::FrequencyChange::UserSelected;
        let frequency_label = editor_frequency_label(self.weekly, frequency_changed, recurrence);
        let zone_name = recurrence.and_then(recurrence_zone_name);
        let one_off = matches!(recurrence, Some(Recurrence::OneOff { .. }));
        let show_custom_days_note = !frequency_changed
            && matches!(recurrence, Some(Recurrence::Weekly { .. }))
            && frequency_label != "Weekdays"
            && frequency_label != "Daily";

        div()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Schedule"),
                    )
                    .child(
                        Button::new("routine-frequency")
                            .label(frequency_label)
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_weekly(cx))),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Time"),
                    )
                    .child(Input::new(&self.time_input).aria_label("Time").w(px(110.)))
                    .when(zone_name.is_none(), |row| {
                        row.child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child("local time"),
                        )
                    }),
            )
            .when_some(zone_name, |panel, zone| {
                panel.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(format!("Time zone: {zone}")),
                )
            })
            .when(show_custom_days_note, |panel| {
                panel.child(
                    div()
                        .w_full()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Custom days. Choose Daily or Weekdays to replace them."),
                )
            })
            .when(self.weekly.is_none() && one_off, |panel| {
                panel.child(
                    div()
                        .w_full()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("This one-off keeps its scheduled time. Choose Daily or Weekdays to change it."),
                )
            })
    }

    fn render_editor_actions(&self, cx: &mut Context<Self>) -> gpui::Div {
        h_flex()
            .justify_end()
            .gap(px(spacing::XS))
            .child(
                Button::new("routine-editor-cancel")
                    .label("Cancel")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| this.close_editor(window, cx))),
            )
            .child(
                Button::new("routine-editor-save")
                    .label(if self.mutation_busy {
                        "Saving…"
                    } else {
                        "Save routine"
                    })
                    .small()
                    .primary()
                    .disabled(
                        self.commands_blocked()
                            || self.selected_target.is_none()
                            || self.edit_base_state == super::EditBaseState::Stale,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_save(window, cx);
                    })),
            )
    }

    fn render_page_header(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let show_header_action =
            self.state.loading || self.state.error || !self.state.rows.is_empty();
        let weak_shell = self.shell.clone();
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(spacing::XXS))
                    .child(
                        Button::new("routines-back")
                            .label(self.data.project_name())
                            .small()
                            .ghost()
                            .w_auto()
                            .flex_shrink_0()
                            .px_0()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let _ = weak_shell.update(cx, AppShell::show_project_home);
                            })),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.text_muted)
                            .child("›"),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.text_muted)
                            .text_size(px(META_SIZE))
                            .child("Routines"),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(px(spacing::SM))
                    .child(
                        page_title("Routines")
                            .min_w_0()
                            .truncate()
                            .whitespace_nowrap(),
                    )
                    .when(show_header_action, |header| {
                        header.child(
                            Button::new("routines-new")
                                .label("New routine")
                                .primary()
                                .flex_shrink_0()
                                .disabled(self.commands_blocked())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_editor(None, window, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Work that runs on a schedule"),
            )
            .into_any_element()
    }

    fn schedule_title_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_title_after_open {
            return;
        }
        self.focus_title_after_open = false;
        cx.on_next_frame(window, |this, window, cx| {
            this.outcome_input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        });
    }
}

impl Render for RoutinesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.schedule_title_focus(window, cx);
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        let content_max_width = (window.bounds().size.width - px(2. * ROUTINES_WINDOW_SIDE_GUTTER))
            .min(px(ROUTINES_MAX_WIDTH));
        let header = self.render_page_header(&theme, cx);
        let compact = window.bounds().size.width < px(1_000.);
        let content = self.render_content(compact, &theme, cx);
        let editor = self.render_editor(&theme, cx);
        let delete_confirmation = self.render_delete_confirmation(&theme, cx);

        div()
            .id("routines-view")
            .size_full()
            .overflow_y_scroll()
            .bg(theme.bg)
            .text_color(theme.text)
            .relative()
            .child(
                div().w_full().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(content_max_width)
                        .px(px(spacing::LG))
                        .pt(px(spacing::XXXL))
                        .pb(px(spacing::XL))
                        .flex()
                        .flex_col()
                        .gap(px(spacing::LG))
                        .child(header)
                        .child(content),
                ),
            )
            .child(editor)
            .child(delete_confirmation)
    }
}

pub(super) fn parse_clock(value: &str) -> Option<(i8, i8)> {
    let (hour, minute) = value.split_once(':')?;
    let hour = hour.parse::<i8>().ok()?;
    let minute = minute.parse::<i8>().ok()?;
    (0..=23).contains(&hour).then_some(())?;
    (0..=59).contains(&minute).then_some(())?;
    Some((hour, minute))
}

pub(super) fn editor_frequency_label(
    weekly: Option<bool>,
    frequency_touched: bool,
    recurrence: Option<&Recurrence>,
) -> String {
    if !frequency_touched && let Some(recurrence) = recurrence {
        return match recurrence {
            Recurrence::OneOff { .. } => "One-time".to_owned(),
            Recurrence::Daily { .. } => "Daily".to_owned(),
            Recurrence::Weekly { weekdays, .. } => weekly_pattern_label(weekdays),
        };
    }
    match weekly {
        Some(true) => "Weekdays".to_owned(),
        Some(false) => "Daily".to_owned(),
        None => "Choose frequency".to_owned(),
    }
}

fn weekly_pattern_label(weekdays: &[jiff::civil::Weekday]) -> String {
    let days = weekdays
        .iter()
        .map(|weekday| weekday_label(weekday.to_monday_one_offset()))
        .collect::<Vec<_>>()
        .join(", ");
    match days.as_str() {
        "Mon, Tue, Wed, Thu, Fri" => "Weekdays".to_owned(),
        "Mon, Tue, Wed, Thu, Fri, Sat, Sun" => "Daily".to_owned(),
        "" => "No days selected".to_owned(),
        _ => days,
    }
}

pub(super) fn recurrence_zone_name(recurrence: &Recurrence) -> Option<&str> {
    match recurrence {
        Recurrence::Daily { zone, .. } | Recurrence::Weekly { zone, .. } => Some(zone.name()),
        Recurrence::OneOff { .. } => None,
    }
}

pub(super) fn edited_recurring_recurrence(
    original: &Recurrence,
    weekly: bool,
    frequency_touched: bool,
    hour: i8,
    minute: i8,
) -> Option<Recurrence> {
    let at_local = match original {
        Recurrence::Daily { at_local, .. } | Recurrence::Weekly { at_local, .. }
            if at_local.hour() == hour && at_local.minute() == minute =>
        {
            *at_local
        }
        _ => jiff::civil::time(hour, minute, 0, 0),
    };
    match (original, weekly, frequency_touched) {
        (Recurrence::Daily { zone, .. } | Recurrence::Weekly { zone, .. }, false, _) => {
            Some(Recurrence::Daily {
                at_local,
                zone: zone.clone(),
            })
        }
        (Recurrence::Daily { zone, .. } | Recurrence::Weekly { zone, .. }, true, true) => {
            Some(Recurrence::Weekly {
                weekdays: standard_weekdays(),
                at_local,
                zone: zone.clone(),
            })
        }
        (Recurrence::Weekly { weekdays, zone, .. }, true, false) => Some(Recurrence::Weekly {
            weekdays: weekdays.clone(),
            at_local,
            zone: zone.clone(),
        }),
        _ => None,
    }
}

fn standard_weekdays() -> Vec<jiff::civil::Weekday> {
    vec![
        jiff::civil::Weekday::Monday,
        jiff::civil::Weekday::Tuesday,
        jiff::civil::Weekday::Wednesday,
        jiff::civil::Weekday::Thursday,
        jiff::civil::Weekday::Friday,
    ]
}

pub(super) fn make_recurrence(weekly: bool, hour: i8, minute: i8) -> Result<Recurrence, ()> {
    let system_zone = jiff::tz::TimeZone::system();
    let zone_name = system_zone.iana_name().unwrap_or("Etc/UTC");
    let zone = ValidatedZone::parse(zone_name).map_err(|_| ())?;
    let at_local = jiff::civil::time(hour, minute, 0, 0);
    if weekly {
        Ok(Recurrence::Weekly {
            weekdays: standard_weekdays(),
            at_local,
            zone,
        })
    } else {
        Ok(Recurrence::Daily { at_local, zone })
    }
}

pub(super) fn recurrence_time(recurrence: &Recurrence) -> String {
    let time = match recurrence {
        Recurrence::OneOff { at } => {
            let local = at.as_utc().with_timezone(&chrono::Local);
            return local.format("%H:%M").to_string();
        }
        Recurrence::Daily { at_local, .. } | Recurrence::Weekly { at_local, .. } => at_local,
    };
    format!("{:02}:{:02}", time.hour(), time.minute())
}

pub(super) fn unchanged_one_off(
    recurrence: &Recurrence,
    hour: i8,
    minute: i8,
) -> Option<Recurrence> {
    (matches!(recurrence, Recurrence::OneOff { .. })
        && recurrence_time(recurrence) == format!("{hour:02}:{minute:02}"))
    .then(|| recurrence.clone())
}

fn compact_routine_row_content(
    title: gpui::AnyElement,
    schedule: gpui::AnyElement,
    status: gpui::AnyElement,
    next: gpui::AnyElement,
    last_run: gpui::AnyElement,
    actions: gpui::AnyElement,
) -> gpui::AnyElement {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(spacing::XS))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(title)
                .child(actions),
        )
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(schedule)
                .child(status)
                .child(next),
        )
        .child(last_run)
        .into_any_element()
}

fn render_schedule_and_seat(
    schedule: String,
    seat: String,
    routine_id: RoutineId,
    theme: &Theme,
) -> gpui::Div {
    let full_schedule = schedule.clone();
    h_flex()
        .min_w_0()
        .flex_1()
        .gap(px(spacing::XS))
        .child(
            div()
                .id(format!("routine-schedule-{routine_id}"))
                .min_w_0()
                .truncate()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(schedule)
                .tooltip(move |window, cx| Tooltip::new(full_schedule.clone()).build(window, cx)),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(theme.text_faint)
                .child("·"),
        )
        .child(
            div()
                .id(format!("routine-seat-{routine_id}"))
                .max_w(px(ROUTINE_SEAT_MAX_WIDTH))
                .min_w_0()
                .truncate()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(seat.clone())
                .tooltip(move |window, cx| Tooltip::new(seat.clone()).build(window, cx)),
        )
}

fn wide_routine_row_content(
    title: gpui::AnyElement,
    schedule: gpui::AnyElement,
    status: gpui::AnyElement,
    next: gpui::AnyElement,
    last_run: gpui::AnyElement,
    actions: gpui::AnyElement,
) -> gpui::AnyElement {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(spacing::SM))
        .child(title)
        .child(schedule)
        .child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(spacing::XS))
                        .child(status)
                        .child(next)
                        .child(last_run),
                )
                .child(actions),
        )
        .into_any_element()
}

fn recurrence_label(recurrence: &hull_core::Recurrence) -> String {
    match recurrence {
        hull_core::Recurrence::OneOff { at } => {
            let at_utc = at.as_utc();
            format!(
                "One-time · {} {}",
                at_utc.with_timezone(&chrono::Local).format("%a %-I:%M %p"),
                local_zone_label_at(at_utc)
            )
        }
        hull_core::Recurrence::Daily { at_local, zone } => {
            let schedule = format!("Daily {}", clock_label(at_local.hour(), at_local.minute()));
            append_zone_label(&schedule, zone.name())
        }
        hull_core::Recurrence::Weekly {
            weekdays,
            at_local,
            zone,
        } => {
            let schedule = format!(
                "{} {}",
                weekly_pattern_label(weekdays),
                clock_label(at_local.hour(), at_local.minute())
            );
            append_zone_label(&schedule, zone.name())
        }
    }
}

pub(super) fn append_zone_label(schedule: &str, zone: &str) -> String {
    format!("{schedule} {}", short_zone_label(zone))
}

fn local_zone_label_at(at_utc: chrono::DateTime<chrono::Utc>) -> String {
    let system_zone = jiff::tz::TimeZone::system();
    let offset_seconds = at_utc
        .with_timezone(&chrono::Local)
        .offset()
        .local_minus_utc();
    local_zone_label(system_zone.iana_name(), offset_seconds)
}

pub(super) fn local_zone_label(zone_name: Option<&str>, offset_seconds: i32) -> String {
    zone_name
        .and_then(recognized_short_zone_label)
        .map_or_else(|| utc_offset_label(offset_seconds), str::to_owned)
}

pub(super) fn utc_offset_label(offset_seconds: i32) -> String {
    if offset_seconds == 0 {
        return "UTC".to_owned();
    }

    let sign = if offset_seconds < 0 { "-" } else { "+" };
    let magnitude = offset_seconds.unsigned_abs();
    let hours = magnitude / 3_600;
    let minutes = (magnitude % 3_600) / 60;
    let seconds = magnitude % 60;

    match (minutes, seconds) {
        (0, 0) => format!("UTC{sign}{hours}"),
        (_, 0) => format!("UTC{sign}{hours}:{minutes:02}"),
        _ => format!("UTC{sign}{hours}:{minutes:02}:{seconds:02}"),
    }
}

pub(super) fn short_zone_label(zone: &str) -> String {
    recognized_short_zone_label(zone).map_or_else(
        || zone.rsplit('/').next().unwrap_or(zone).replace('_', " "),
        str::to_owned,
    )
}

fn recognized_short_zone_label(zone: &str) -> Option<&'static str> {
    Some(match zone {
        "America/Los_Angeles" | "America/Vancouver" | "America/Tijuana" => "PT",
        "America/Denver" | "America/Edmonton" | "America/Boise" => "MT",
        "America/Chicago" | "America/Winnipeg" | "America/Mexico_City" => "CT",
        "America/New_York" | "America/Toronto" | "America/Detroit" => "ET",
        "America/Phoenix" => "MST",
        "Etc/UTC" | "UTC" => "UTC",
        _ => return None,
    })
}

fn next_run_label(
    routine: &RoutineDefinition,
    preview: Option<&Result<RoutineNextRunPreview, crate::shell::runtime_data::ProjectLoadError>>,
) -> String {
    let Some(preview) = preview else {
        return "Loading next run…".to_owned();
    };
    let Ok(RoutineNextRunPreview::Stored {
        routine: preview_id,
        revision,
        due,
    }) = preview
    else {
        return next_run_fallback_label(preview).to_owned();
    };
    if *preview_id != routine.id || *revision != routine.revision {
        return "Refreshing next run…".to_owned();
    }
    if due.resolved_at.is_none() {
        return "Time unresolved".to_owned();
    }
    match &due.nominal {
        NominalScheduledOccurrenceKey::OneOff { .. } => {
            let Some(resolved_at) = due.resolved_at else {
                return "No next run".to_owned();
            };
            let at_utc = resolved_at.as_utc();
            format!(
                "Next: {} {}",
                at_utc.with_timezone(&chrono::Local).format("%a %-I:%M %p"),
                local_zone_label_at(at_utc)
            )
        }
        NominalScheduledOccurrenceKey::Recurring {
            local, zone_name, ..
        } => {
            let weekday = weekday_label(local.date().weekday().to_monday_one_offset());
            let time = local.time();
            format!(
                "Next: {} {} {}",
                weekday,
                clock_label(time.hour(), time.minute()),
                short_zone_label(zone_name),
            )
        }
    }
}

pub(super) fn next_run_fallback_label(
    preview: &Result<RoutineNextRunPreview, crate::shell::runtime_data::ProjectLoadError>,
) -> &'static str {
    match preview {
        Err(_) => "Next run unavailable",
        Ok(RoutineNextRunPreview::Missing) => "Routine unavailable",
        Ok(RoutineNextRunPreview::Disabled) => "Paused",
        Ok(RoutineNextRunPreview::Unavailable) => "Next run pending",
        Ok(RoutineNextRunPreview::Stored { due, .. }) if due.resolved_at.is_none() => {
            "Time unresolved"
        }
        Ok(RoutineNextRunPreview::Stored { .. }) => "Refreshing next run…",
    }
}

fn next_run_tooltip(
    routine: &RoutineDefinition,
    preview: Option<&Result<RoutineNextRunPreview, crate::shell::runtime_data::ProjectLoadError>>,
) -> Option<String> {
    let preview = preview?;
    let reason = match preview {
        Err(crate::shell::runtime_data::ProjectLoadError::Busy) => {
            "The routine preview is busy. Use Retry to check again."
        }
        Err(
            crate::shell::runtime_data::ProjectLoadError::Runtime(_)
            | crate::shell::runtime_data::ProjectLoadError::TaskFailed(_),
        ) => "Hull could not load a schedule preview. Use Retry to check again.",
        Err(crate::shell::runtime_data::ProjectLoadError::ExecutorStopped) => {
            "The schedule preview stopped before it could finish. Use Retry to check again."
        }
        Ok(RoutineNextRunPreview::Missing) => "This routine no longer exists.",
        Ok(RoutineNextRunPreview::Disabled) => "This routine is paused.",
        Ok(RoutineNextRunPreview::Unavailable) => {
            "Hull could not determine a future occurrence for this schedule."
        }
        Ok(RoutineNextRunPreview::Stored {
            routine: preview_id,
            revision,
            due,
        }) if *preview_id != routine.id || *revision != routine.revision => {
            "This preview belongs to an earlier version of the routine."
        }
        Ok(RoutineNextRunPreview::Stored { due, .. }) if due.resolved_at.is_none() => {
            "The scheduled local time does not resolve in its time zone."
        }
        Ok(RoutineNextRunPreview::Stored { .. }) => return None,
    };
    Some(reason.to_owned())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EditorKeyAction {
    Close,
    Next,
    Previous,
    Unhandled,
}

pub(super) fn editor_key_action(key: &str, shift: bool, other_modifiers: bool) -> EditorKeyAction {
    if key.eq_ignore_ascii_case("escape") && !shift && !other_modifiers {
        EditorKeyAction::Close
    } else if key.eq_ignore_ascii_case("tab") && !other_modifiers {
        if shift {
            EditorKeyAction::Previous
        } else {
            EditorKeyAction::Next
        }
    } else {
        EditorKeyAction::Unhandled
    }
}

pub(super) fn last_run_display<Tz: chrono::TimeZone>(
    last_run: Option<hull_runtime::RoutineLastRun>,
    now: Timestamp,
    timezone: &Tz,
) -> (String, Option<String>)
where
    Tz::Offset: std::fmt::Display,
{
    let Some(last_run) = last_run else {
        return ("Not run yet".to_owned(), None);
    };
    let state = match last_run.state {
        hull_runtime::RoutineLastRunState::Ok => "Succeeded",
        hull_runtime::RoutineLastRunState::Failed => "Failed",
        hull_runtime::RoutineLastRunState::Uncertain => "Outcome uncertain",
    };
    let formatted = format_local_timestamp(last_run.at, now, timezone);
    (
        format!("{state} · {}", formatted.compact),
        Some(format!("{state} · {}", formatted.full)),
    )
}

pub(super) fn one_off_last_run_display<Tz: chrono::TimeZone>(
    last_run: Option<hull_runtime::RoutineLastRun>,
    now: Timestamp,
    timezone: &Tz,
) -> (String, Option<String>)
where
    Tz::Offset: std::fmt::Display,
{
    let (label, tooltip) = last_run_display(last_run, now, timezone);
    if last_run.is_some_and(|run| run.state == hull_runtime::RoutineLastRunState::Ok) {
        let time = label.strip_prefix("Succeeded · ").unwrap_or(&label);
        (format!("Ran {time}"), tooltip)
    } else {
        (label, tooltip)
    }
}

fn render_last_run(
    last_run: Option<hull_runtime::RoutineLastRun>,
    routine_id: RoutineId,
    compact: bool,
    queued: bool,
    one_off: bool,
    theme: &Theme,
) -> impl IntoElement {
    let failed = !queued
        && last_run.is_some_and(|run| run.state == hull_runtime::RoutineLastRunState::Failed);
    let uncertain = !queued
        && last_run.is_some_and(|run| run.state == hull_runtime::RoutineLastRunState::Uncertain);
    let run_label = if queued {
        Some("Run status")
    } else if one_off && last_run.is_some() {
        None
    } else if uncertain {
        Some("Latest run")
    } else {
        Some("Last run")
    };
    let (label, full_tooltip) = if queued {
        (
            "Queued".to_owned(),
            Some("Run now was accepted. The row updates when the run completes.".to_owned()),
        )
    } else if one_off {
        one_off_last_run_display(last_run, Timestamp::now(), &chrono::Local)
    } else {
        last_run_display(last_run, Timestamp::now(), &chrono::Local)
    };
    let mut element = div()
        .id(format!("routine-last-run-{routine_id}"))
        .when(compact, gpui::Styled::w_full)
        .when(!compact, gpui::Styled::w_auto)
        .flex_shrink_0()
        .flex()
        .when(compact, |element| {
            element.items_center().gap(px(spacing::SM))
        })
        .when(!compact, |element| {
            element.flex_col().gap(px(spacing::XXXS))
        });
    if let Some(run_label) = run_label {
        element = element.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .child(run_label),
        );
    }
    if compact && run_label.is_some() {
        element = element.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .child("·"),
        );
    }
    element.child(
        div()
            .id(format!("routine-last-run-value-{routine_id}"))
            .text_size(px(META_SIZE))
            .text_color(if failed {
                theme.status_error
            } else if uncertain || queued {
                theme.status_waiting
            } else {
                theme.text_muted
            })
            .child(label)
            .when_some(full_tooltip, |element, full| {
                element.tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
            }),
    )
}

pub(super) fn weekday_label(monday_one_offset: i8) -> &'static str {
    ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        .get(usize::try_from(monday_one_offset - 1).unwrap_or_default())
        .copied()
        .unwrap_or("Day")
}
