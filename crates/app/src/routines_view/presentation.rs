use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::theme::ActiveHullTheme as _;
use gpui_kit::base::ElementExt as _;
mod declared_result;
mod editor;
mod labels;
mod rows;
use crate::components::page_title;
pub(super) use editor::{
    EditorKeyAction, editor_key_action, one_off_schedule, parse_clock, recurrence_time,
    recurring_schedule,
};
use labels::{next_run_label, next_run_tooltip, recurrence_label, render_last_run};
use rows::{RoutineRowContent, render_schedule, render_seat, routine_row_content};

const ROUTINE_NEW_BUTTON_WIDTH: f32 = 112.0;
const ROUTINE_RUN_BUTTON_WIDTH: f32 = 100.0;
const ROUTINE_CARD_MIN_HEIGHT: f32 = 126.0;

impl RoutinesView {
    fn render_rows(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut rows = div().flex().flex_col().gap(px(spacing::SM)).w_full();
        for routine in &self.state.rows {
            let last_run = self.state.last_runs.get(&routine.id).copied().flatten();
            let detail = self.declared_result.as_ref().filter(|detail| {
                detail.selection == self.selection
                    && detail.routine == routine.id
                    && Some(detail.last_run) == last_run
            });
            rows = rows.child(self.render_row(routine, detail, cx));
        }
        rows
    }

    fn render_row(
        &self,
        routine: &RoutineDefinition,
        detail: Option<&DeclaredResultDetail>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let last_run = self.state.last_runs.get(&routine.id).copied().flatten();
        let schedule_label = recurrence_label(&routine.recurrence);
        let seat = self.seat_names.get(&routine.target);
        let title = div()
            .min_w_0()
            .text_size(px(crate::theme::LARGE_BODY_SIZE))
            .line_height(px(crate::theme::BODY_LINE_HEIGHT))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .when(!routine.enabled, |title| title.text_color(theme.text_muted))
            .child(routine.work.outcome.clone())
            .into_any_element();
        let seat = render_seat(seat, routine.target, routine.id, cx).into_any_element();
        let schedule = render_schedule(schedule_label, routine.id, cx).into_any_element();
        let status = h_flex()
            .flex_shrink_0()
            .items_center()
            .line_height(px(crate::theme::BODY_LINE_HEIGHT))
            .gap(px(spacing::XXS))
            .child(div().text_color(theme.text_muted).child("·"))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(if routine.enabled { "Active" } else { "Paused" }),
            )
            .into_any_element();
        let next = self.render_next_run_cell(routine, cx);
        let result_last_run = last_run;
        let result_available = result_last_run.is_some_and(|run| run.has_declared_result);
        let queued = accepted_run_is_queued(
            self.accepted_runs.get(&routine.id).copied(),
            self.selection,
            routine.id,
            last_run,
        );
        let command_busy = self.commands_blocked();
        let run_now_blocked_reason = run_now_blocked_reason(command_busy, queued);
        let one_off = matches!(routine.recurrence, hull_core::Recurrence::OneOff { .. });
        let last_run =
            render_last_run(last_run, routine.id, queued, one_off, cx).into_any_element();
        let expanded = detail.is_some();
        let actions = Self::render_routine_actions(
            routine,
            result_last_run,
            result_available,
            expanded,
            run_now_blocked_reason,
            (command_busy, self.selection),
            cx,
        )
        .into_any_element();
        let row_content = RoutineRowContent {
            title,
            seat,
            status,
            schedule,
            next,
            last_run,
            last_label: if queued {
                "Run status"
            } else {
                "Last recorded run"
            },
            last_icon: if queued {
                gpui_kit::assets::IconName::LoaderCircle
            } else if result_last_run.is_some_and(|run| {
                matches!(
                    run.state,
                    hull_core::RoutineLastRunState::Failed
                        | hull_core::RoutineLastRunState::Interrupted
                )
            }) {
                gpui_kit::assets::IconName::CircleX
            } else if result_last_run.is_some() {
                gpui_kit::assets::IconName::CircleCheck
            } else {
                gpui_kit::assets::IconName::CircleMinus
            },
            actions,
        };
        let content = routine_row_content(row_content, cx);
        let row = crate::hull_row::HullRow::new(format!("routine-row-{}", routine.id))
            .interaction_feedback(false)
            .w_full()
            .min_w_0()
            .items_start()
            .px(px(spacing::MD))
            .py(px(spacing::SM));
        let mut item = crate::components::outlined_surface(div(), theme)
            .id(format!("routine-card-{}", routine.id))
            .debug_selector(|| "routine-card".to_owned())
            .w_full()
            .min_h(px(ROUTINE_CARD_MIN_HEIGHT))
            .flex()
            .flex_col()
            .child(row.child(content));
        if let Some(detail) = detail {
            item = item.child(declared_result::render_declared_result_detail(
                routine.id,
                detail,
                &self.declared_result_focus,
                cx,
            ));
        }
        item
    }

    fn render_next_run_cell(
        &self,
        routine: &RoutineDefinition,
        cx: &gpui::App,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let already_ran = self
            .state
            .last_runs
            .get(&routine.id)
            .is_some_and(Option::is_some);
        if !routine.enabled
            || (matches!(routine.recurrence, hull_core::Recurrence::OneOff { .. }) && already_ran)
        {
            return div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("—")
                .into_any_element();
        }
        let next = next_run_label(routine);
        let next = next.strip_prefix("Next: ").unwrap_or(&next).to_owned();
        div()
            .id(format!("routine-next-{}", routine.id))
            .min_w_0()
            .line_height(px(crate::theme::BODY_LINE_HEIGHT))
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(next)
            .when_some(next_run_tooltip(routine), |element, reason| {
                element.tooltip(move |window, cx| Tooltip::new(reason.clone()).build(window, cx))
            })
            .into_any_element()
    }

    fn render_routine_actions(
        routine: &RoutineDefinition,
        last_run: Option<hull_core::RoutineLastRun>,
        result_available: bool,
        expanded: bool,
        run_now_blocked_reason: Option<&'static str>,
        (command_busy, delete_selection): (bool, ProjectSelection),
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let routine_for_pause = routine.clone();
        let routine_for_delete = routine.clone();
        let routine_for_edit = routine.clone();
        let routine_for_run = routine.clone();
        let routine_for_skip = routine.clone();
        let routine_id = routine.id;
        let result_handler = Rc::new(cx.listener(move |this, _, _, cx| {
            this.toggle_declared_result(routine_id, last_run, cx);
        }));
        let conversation_handler = Rc::new(cx.listener(move |this, _, _, cx| {
            if let Some(run) = last_run
                && this.selection.project() == run.project
            {
                cx.emit(RoutinesEvent::OpenConversation {
                    seat: run.seat,
                    task: run.task,
                });
            }
        }));
        let pause_handler = Rc::new(cx.listener(move |this, _, _, cx| {
            if this.selection == delete_selection
                && this.state.rows.iter().any(|routine| {
                    routine.id == routine_for_pause.id
                        && routine.revision == routine_for_pause.revision
                        && routine.enabled == routine_for_pause.enabled
                })
            {
                this.pause_or_resume(&routine_for_pause, cx);
            }
        }));
        let skip_handler = Rc::new(cx.listener(move |this, _, _, cx| {
            if this.selection == delete_selection && this.state.rows.contains(&routine_for_skip) {
                this.skip_next(&routine_for_skip, cx);
            }
        }));
        let edit_handler = Rc::new(cx.listener(move |this, _, window, cx| {
            this.open_editor(Some(&routine_for_edit), window, cx);
        }));
        let delete_handler = Rc::new(cx.listener(move |this, _, window, cx| {
            if this.selection == delete_selection
                && this.confirm_delete.is_none()
                && this.state.rows.iter().any(|routine| {
                    routine.id == routine_for_delete.id
                        && routine.revision == routine_for_delete.revision
                })
            {
                this.confirm_delete = Some(routine_for_delete.clone());
                this.mount_delete_dialog(Rc::new(()), window, cx);
                cx.notify();
            }
        }));
        let enabled = routine.enabled;
        let skippable = enabled
            && routine.next_due.is_some()
            && !matches!(routine.recurrence, hull_core::Recurrence::OneOff { .. });
        h_flex()
            .items_center()
            .justify_end()
            .gap(px(spacing::XS))
            .child(
                action_button(
                    format!("routine-run-{}", routine.id),
                    ActionVariant::Default,
                    ActionSize::Default,
                )
                .label("Run now")
                .w(px(ROUTINE_RUN_BUTTON_WIDTH))
                .h(px(crate::theme::CONTROL_HEIGHT))
                .bg(cx.hull_theme().bg)
                .disabled(run_now_blocked_reason.is_some())
                .when_some(run_now_blocked_reason, |button, reason| {
                    button.tooltip(reason)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run_now(&routine_for_run, delete_selection, cx);
                })),
            )
            .child(
                action_button(
                    format!("routine-actions-{}", routine.id),
                    ActionVariant::Icon,
                    ActionSize::Small,
                )
                .icon(IconName::Ellipsis)
                .h(px(crate::theme::CONTROL_HEIGHT_SM))
                .disabled(command_busy)
                .tooltip("Routine actions")
                .accessibility_label("Routine actions")
                .dropdown_menu(move |menu, _, _| {
                    let menu = if result_available {
                        menu.item(
                            PopupMenuItem::new(if expanded { "Hide result" } else { "Result" })
                                .on_click({
                                    let handler = Rc::clone(&result_handler);
                                    move |event, window, app| handler(event, window, app)
                                }),
                        )
                    } else {
                        menu
                    };
                    let menu = if last_run.is_some() {
                        menu.item(PopupMenuItem::new("Open conversation").on_click({
                            let handler = Rc::clone(&conversation_handler);
                            move |event, window, app| handler(event, window, app)
                        }))
                    } else {
                        menu
                    };
                    let menu = menu.item(PopupMenuItem::new("Edit").on_click({
                        let handler = Rc::clone(&edit_handler);
                        move |event, window, app| handler(event, window, app)
                    }));
                    let menu = if skippable {
                        menu.item(PopupMenuItem::new("Skip next run").on_click({
                            let handler = Rc::clone(&skip_handler);
                            move |event, window, app| handler(event, window, app)
                        }))
                    } else {
                        menu
                    };
                    menu.item(
                        PopupMenuItem::new(if enabled { "Pause" } else { "Resume" }).on_click({
                            let handler = Rc::clone(&pause_handler);
                            move |event, window, app| handler(event, window, app)
                        }),
                    )
                    .separator()
                    .item(PopupMenuItem::new("Delete").danger().on_click({
                        let handler = Rc::clone(&delete_handler);
                        move |event, window, app| handler(event, window, app)
                    }))
                }),
            )
    }

    fn render_content(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        use crate::toast_stack::ToastWindowExt as _;

        let mut content = div().flex().flex_col().w_full().gap(px(spacing::MD));
        if self.state.loading && self.state.rows.is_empty() {
            content = content.child(loading_status("routines-loading", "Loading routines…", cx));
        } else if let Some(request) = self.state.failed_initial_request(self.selection) {
            let selection = self.selection;
            content = content.child(error_state(
                "routines-retry",
                "Couldn't load routines.",
                false,
                cx.listener(move |this, _, _, cx| {
                    if this.selection == selection
                        && this.state.failed_initial_request(selection) == Some(request)
                    {
                        this.reload(cx);
                    }
                }),
                cx,
            ));
        } else if self.state.rows.is_empty() && self.state.next_offset.is_none() {
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(spacing::SM))
                    .child(empty_state(
                        gpui_kit::assets::IconName::CalendarClock,
                        "No routines yet",
                        "Schedule work to run on its own, like a daily review.",
                        cx,
                    )),
            );
        } else if !self.state.rows.is_empty() {
            content = content.child(self.render_rows(cx));
        }
        if let Some(notice) = self.revision_conflict {
            content = content.child(self.render_revision_conflict_notice(notice, cx));
        } else if let Some(error) = self.mutation_error.clone()
            && !window.has_toast::<Self>(cx)
        {
            let selection = self.selection;
            let command = self.pending_command.clone();
            let recovery_only = command.is_some();
            let disabled = self.mutation_busy || command.is_none();
            let message = error.to_string();
            let retry = cx.listener(move |this, _, _, cx| {
                if this.selection == selection
                    && this
                        .mutation_error
                        .as_ref()
                        .is_some_and(|current| std::rc::Rc::ptr_eq(current, &error))
                    && this.revision_conflict.is_none()
                    && !this.mutation_busy
                    && this.pending_command == command
                {
                    this.retry_command(cx);
                }
            });
            let recovery = if recovery_only {
                action_button(
                    "routine-mutation-retry",
                    ActionVariant::Default,
                    ActionSize::Small,
                )
                .label("Retry routine change")
                .disabled(disabled)
                .on_click(retry)
                .into_any_element()
            } else {
                error_state("routine-mutation-retry", message, disabled, retry, cx)
                    .into_any_element()
            };
            content = content.child(h_flex().w_full().child(recovery));
        } else if self.mutation_busy {
            content = content.child(loading_status("routine-saving", "Saving routine…", cx));
        }
        content.into_any_element()
    }

    fn render_revision_conflict_notice(
        &self,
        notice: super::RevisionConflictNotice,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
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
                let selection = self.selection;
                let request = self.state.request();
                notice_row = notice_row.child(
                    action_button(
                        "routine-conflict-refresh",
                        ActionVariant::Quiet,
                        ActionSize::Small,
                    )
                    .label("Refresh list")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.retry_conflict_refresh(selection, notice, request, cx);
                    })),
                );
            }
            super::RevisionConflictStage::Refreshed => {
                let selection = self.selection;
                let request = self.state.request();
                let draft_revision = |view: &Self| {
                    view.conflict_draft
                        .as_ref()
                        .map(|draft| (draft.editing.id, draft.editing.revision))
                };
                let displayed_draft = draft_revision(self);
                let owns_conflict = move |view: &Self| {
                    view.selection == selection
                        && view.revision_conflict == Some(notice)
                        && view.state.request() == request
                        && draft_revision(view) == displayed_draft
                };
                if displayed_draft
                    .is_some_and(|(routine, _)| notice.edited_routine == Some(routine))
                {
                    notice_row = notice_row.child(
                        action_button(
                            "routine-conflict-review-draft",
                            ActionVariant::Quiet,
                            ActionSize::Small,
                        )
                        .label("Review draft")
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if owns_conflict(this) {
                                    this.review_conflict_draft(window, cx);
                                }
                            },
                        )),
                    );
                }
                notice_row = notice_row.child(
                    action_button(
                        "routine-conflict-dismiss",
                        ActionVariant::Quiet,
                        ActionSize::Small,
                    )
                    .label(if notice.edited_routine.is_some() {
                        "Discard draft"
                    } else {
                        "Dismiss"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if owns_conflict(this) {
                            this.dismiss_conflict_notice(cx);
                        }
                    })),
                );
            }
        }
        notice_row.into_any_element()
    }

    fn render_page_header(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let roster_available =
            self.roster_availability == crate::view_model::RosterAvailability::Available;
        let no_seats = roster_available && self.seat_names.is_empty();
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
                        action_button("routines-back", ActionVariant::Quiet, ActionSize::Small)
                            .label(self.data.project_name())
                            .w_auto()
                            .flex_shrink_0()
                            // The label shares the title's left edge; the quiet button's padding sits outside it.
                            .ml(px(-spacing::SM))
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(RoutinesEvent::ShowProjectHome)),
                            ),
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
                        action_button("routines-new", ActionVariant::Primary, ActionSize::Default)
                            .label("New routine")
                            .w(px(ROUTINE_NEW_BUTTON_WIDTH))
                            .flex_shrink_0()
                            .disabled(self.commands_blocked() || !roster_available || no_seats)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_editor(None, window, cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(BODY_SIZE))
                            .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child("Work that runs on a schedule"),
                    )
                    .when(no_seats, |row| {
                        row.child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child("Add a seat to this project before creating a routine."),
                        )
                    }),
            )
            .into_any_element()
    }

    fn schedule_title_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_title_after_open {
            return;
        }
        self.focus_title_after_open = false;
        let Some((Some(owner), intent)) = self.editor_dialog.clone() else {
            return;
        };
        let focused = window.focused(cx);
        cx.on_next_frame(window, move |this, window, cx| {
            if this
                .editor_dialog
                .as_ref()
                .is_some_and(|(_, current)| Rc::ptr_eq(current, &intent))
                && window.focused(cx) == focused
                && owner.contains_focused(window, cx)
            {
                this.outcome_input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
            }
        });
    }
}

impl Render for RoutinesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.schedule_title_focus(window, cx);
        let theme = cx.hull_theme();
        let content_max_width = px(ROUTINES_MAX_WIDTH);
        let narrow = window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT);
        let header = self.render_page_header(cx);
        let content = self.render_content(window, cx);
        let scroll = self.list_scroll.clone();
        let next = self
            .state
            .request()
            .zip(self.state.next_offset)
            .filter(|_| {
                self.paging_visible
                    && !self.state.loading
                    && self.state.paging_state == RoutinePagingState::Idle
            });
        let selection = self.selection;
        let view = cx.weak_entity();

        div()
            .on_children_prepainted(move |_, window, _| {
                if let Some((request, offset)) = next
                    && scroll.max_offset().y + scroll.offset().y <= px(64.)
                {
                    let view = view.clone();
                    let scroll = scroll.clone();
                    window.on_next_frame(move |_, cx| {
                        view.update(cx, |view, cx| {
                            if view.paging_visible
                                && view.selection == selection
                                && view.state.request() == Some(request)
                                && view.state.next_offset == Some(offset)
                                && !view.state.loading
                                && view.state.paging_state == RoutinePagingState::Idle
                                && scroll.max_offset().y + scroll.offset().y <= px(64.)
                            {
                                view.load_more_routines(cx);
                            }
                        })
                        .ok();
                    });
                }
            })
            .id("routines-view")
            .size_full()
            .track_scroll(&self.list_scroll)
            .track_focus(&self.list_focus)
            .tab_stop(true)
            .overflow_y_scroll()
            .bg(theme.bg)
            .text_color(theme.text)
            .relative()
            .child(
                div().w_full().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(content_max_width)
                        .px(px(if narrow { spacing::MD } else { spacing::LG }))
                        .pt(px(spacing::XXXL))
                        .pb(px(spacing::XL))
                        .flex()
                        .flex_col()
                        .gap(px(spacing::LG + spacing::XXS))
                        .child(header)
                        .child(content),
                ),
            )
    }
}
