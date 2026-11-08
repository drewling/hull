use super::*;
mod editor;
mod labels;
use crate::components::{empty_state_note, page_title};
pub(super) use editor::{
    EditorKeyAction, edited_recurring_recurrence, editor_key_action, make_recurrence, parse_clock,
    recurrence_time, unchanged_one_off,
};
#[cfg(test)]
pub(super) use editor::{editor_frequency_label, recurrence_zone_name};
#[cfg(test)]
pub(super) use labels::{
    append_zone_label, last_run_display, local_zone_label, one_off_last_run_display,
    short_zone_label,
};
use labels::{next_run_label, next_run_tooltip, recurrence_label, render_last_run};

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
        } else if self.state.rows.is_empty() && self.state.next_offset.is_none() {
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
                    )),
            );
        } else if !self.state.rows.is_empty() {
            content = content.child(self.render_rows(compact, theme, cx));
        }
        if self.state.next_offset.is_some() {
            let control = if self.state.paging_state == super::RoutinePagingState::Loading {
                loading_state("Loading more routines…", theme).into_any_element()
            } else if self.state.paging_state == super::RoutinePagingState::Error {
                error_state(
                    "routines-page-retry",
                    "Couldn't load more routines.",
                    false,
                    cx.listener(|this, _, _, cx| this.load_more_routines(cx)),
                    theme,
                )
                .into_any_element()
            } else {
                Button::new("routine-load-more")
                    .label("Load more")
                    .small()
                    .outline()
                    .disabled(self.state.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.load_more_routines(cx)))
                    .into_any_element()
            };
            content = content.child(h_flex().w_full().mt(px(spacing::XS)).child(control));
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

    fn render_page_header(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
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
                    .child(
                        Button::new("routines-new")
                            .label("New routine")
                            .primary()
                            .flex_shrink_0()
                            .disabled(self.commands_blocked())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_editor(None, window, cx);
                            })),
                    ),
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
