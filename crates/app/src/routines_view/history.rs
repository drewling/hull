use super::*;
use crate::components::link_action;
use crate::theme::ActiveHullTheme as _;
use hull_core::RoutineLastRun;

pub(super) struct History {
    pub(super) routine: RoutineId,
    last_run: Option<RoutineLastRun>,
    rows: Vec<RoutineLastRun>,
    page: Page,
    task: Option<Task<()>>,
}

#[derive(PartialEq, Eq)]
enum Page {
    More,
    End,
    Failed,
}

impl RoutinesView {
    pub(super) fn toggle_history(
        &mut self,
        routine: RoutineId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.history.as_ref().is_some_and(|h| h.routine == routine) {
            self.hide_history(window, cx);
            return;
        }
        if !self.state.rows.iter().any(|row| row.id == routine) {
            return;
        }
        self.declared_result = None;
        self.declared_result_task = None;
        self.history_return = Some((routine, cx.focus_handle().tab_stop(true)));
        self.history = Some(History {
            routine,
            last_run: self.state.last_runs.get(&routine).copied().flatten(),
            rows: Vec::new(),
            page: Page::More,
            task: None,
        });
        self.load_history(routine, cx);
        cx.on_next_frame(window, move |view, window, cx| {
            if view.history.as_ref().is_some_and(|h| h.routine == routine) {
                view.history_focus.focus(window, cx);
            }
        });
    }
    fn hide_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.history = None;
        if let Some((_, focus)) = &self.history_return {
            focus.focus(window, cx);
        }
        cx.notify();
    }
    pub(super) fn refresh_history(&mut self, cx: &mut Context<Self>) {
        let Some(history) = &mut self.history else {
            return;
        };
        let routine = history.routine;
        if !self
            .state
            .rows
            .iter()
            .any(|row| row.id == routine && matches!(row.recurrence, Recurrence::Interval { .. }))
        {
            self.history = None;
            return;
        }
        let latest = self.state.last_runs.get(&routine).copied().flatten();
        if history.last_run != latest {
            // Offsets shift whenever another run ends. Start again from the newest run.
            history.task = None;
            history.last_run = latest;
            history.rows.clear();
            self.load_history(routine, cx);
        }
    }
    fn load_history(&mut self, routine: RoutineId, cx: &mut Context<Self>) {
        let Some(history) = self
            .history
            .as_mut()
            .filter(|h| h.routine == routine && h.task.is_none())
        else {
            return;
        };
        let data = self.data.clone();
        let offset = history.rows.len();
        let selection = self.selection;
        history.task = Some(cx.spawn(async move |this, cx| {
            let page = data.routine_history(routine, offset).await;
            // Closing the window releases the view.
            this.update(cx, |view, cx| {
                if view.selection != selection {
                    return;
                }
                let Some(history) = view
                    .history
                    .as_mut()
                    .filter(|h| h.routine == routine && h.rows.len() == offset)
                else {
                    return;
                };
                history.task = None;
                history.page = match page {
                    Ok(rows) => {
                        let more = rows.len() == 25;
                        history.rows.extend(rows);
                        if more { Page::More } else { Page::End }
                    }
                    Err(_) => Page::Failed,
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn render_history(
        &self,
        history: &History,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let routine = history.routine;
        let mut panel = div()
            .id(format!("routine-history-{routine}"))
            .key_context("RoutineHistory")
            .track_focus(&self.history_focus)
            .on_action(
                cx.listener(|view, _: &gpui_kit::base::actions::Cancel, window, cx| {
                    view.hide_history(window, cx)
                }),
            )
            .flex()
            .flex_col()
            .w_full()
            .px(px(spacing::MD))
            .py(px(spacing::XS))
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(META_SIZE))
            .child(
                h_flex()
                    .justify_between()
                    .text_color(theme.text_muted)
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Run history"),
                    )
                    .child(
                        link_action("hide-history", "Hide")
                            .accessibility_label("Hide run history")
                            .on_click(
                                cx.listener(|view, _, window, cx| view.hide_history(window, cx)),
                            ),
                    ),
            );
        for &run in &history.rows {
            let time = presentation::local_run_time(run.at);
            let status = presentation::run_state(run.state);
            let color = if run.state == hull_core::RoutineLastRunState::Failed {
                theme.status_error
            } else {
                theme.text_muted
            };
            panel = panel.child(
                crate::hull_row::HullRow::new(format!("history-run-{}", run.occurrence))
                    .focusable()
                    .items_center()
                    .justify_between()
                    .py(px(spacing::XS))
                    .accessibility_label(format!("{time}, {status}. Open conversation"))
                    .child(time)
                    .child(div().text_color(color).child(status))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.selection.project() == run.project && run.routine == routine {
                            cx.emit(RoutinesEvent::OpenConversation {
                                seat: run.seat,
                                task: run.task,
                            });
                        }
                    })),
            );
        }
        if history.task.is_some() {
            return panel.child(loading_status(
                "routine-history-loading",
                "Loading run history…",
                cx,
            ));
        }
        match history.page {
            Page::End => panel.when(history.rows.is_empty(), |panel| {
                panel.child(div().text_color(theme.text_muted).child("No runs yet"))
            }),
            Page::More | Page::Failed => {
                let failed = history.page == Page::Failed;
                panel.child(
                    h_flex()
                        .justify_between()
                        .when(failed, |row| row.child("Couldn't load run history."))
                        .child(
                            link_action("history-page", if failed { "Retry" } else { "Load more" })
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.history_focus.focus(window, cx);
                                    view.load_history(routine, cx);
                                })),
                        ),
                )
            }
        }
    }
}
