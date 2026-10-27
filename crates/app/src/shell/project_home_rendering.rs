use super::project_home_age::{active_time_label, waiting_time_label};
use super::*;
use crate::components::status_chip;
use gpui_component::FocusableExt;

pub(super) fn project_home_view(
    model: Option<&ProjectHomeModel>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> gpui::AnyElement {
    let project_name = model.map_or("Project", ProjectHomeModel::project_name);
    let new_work_shortcut = cx
        .try_global::<crate::keymap::KeymapState>()
        .and_then(|keymap| {
            keymap
                .chord(crate::keymap::ActionId::NewWork)
                .map(str::to_owned)
        });
    let mut content = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP))
        .child(project_home_header(
            project_name,
            model,
            theme,
            shell,
            new_work_shortcut,
        ));
    if let Some(model) = model {
        content = content.child(project_home_sections(model, theme, shell, window, cx));
    }
    div()
        .id("project-home-scroll")
        .flex_1()
        .h_full()
        .overflow_y_scroll()
        .bg(theme.bg)
        .child(
            div().w_full().flex().justify_center().child(
                div()
                    .w_full()
                    .max_w(px(PROJECT_HOME_MAX_WIDTH))
                    .px(px(spacing::LG))
                    .py(px(spacing::XL))
                    .child(content),
            ),
        )
        .into_any_element()
}

pub(super) fn project_scope_view(
    model: Option<&ProjectHomeModel>,
    scope: hull_core::Scope,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> gpui::AnyElement {
    let resolved = model
        .filter(|model| model.project == scope.project())
        .and_then(|model| match &model.mission_tree {
            ProjectHomeSection::Ready(snapshot) if snapshot.project == scope.project() => {
                let mission_id = scope.mission()?;
                let mission = snapshot
                    .missions
                    .iter()
                    .find(|item| item.id == mission_id)?;
                if let Some(slice_id) = scope.slice() {
                    let slice = mission.slices.iter().find(|item| item.id == slice_id)?;
                    Some((slice.name.as_str(), slice.needs_you_count))
                } else {
                    Some((mission.name.as_str(), mission.needs_you_count))
                }
            }
            _ => None,
        });
    let unresolved_message = match model {
        None => "Loading mission details…",
        Some(model) => match &model.mission_tree {
            ProjectHomeSection::Loading => "Loading mission details…",
            ProjectHomeSection::Failed(_) => "Mission details unavailable",
            ProjectHomeSection::Ready(_) => "This mission or slice is no longer available.",
        },
    };
    let weak = shell.clone();
    let mut content = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP))
        .child(
            Button::new("project-scope-back")
                .label("Back to project")
                .small()
                .ghost()
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, AppShell::show_project_home);
                }),
        );
    content = if let Some((name, needs_you_count)) = resolved {
        content
            .child(
                div()
                    .text_size(px(PAGE_TITLE_SIZE))
                    .line_height(px(PAGE_TITLE_LINE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.to_owned()),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!("{needs_you_count} waiting on you")),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Scoped work items and decision details are not available yet."),
            )
    } else {
        content.child(
            div()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child(unresolved_message),
        )
    };
    div()
        .id("project-scope-scroll")
        .flex_1()
        .h_full()
        .overflow_y_scroll()
        .bg(theme.bg)
        .child(
            div().w_full().flex().justify_center().child(
                div()
                    .w_full()
                    .max_w(px(PROJECT_HOME_MAX_WIDTH))
                    .px(px(spacing::LG))
                    .py(px(spacing::XL))
                    .child(content),
            ),
        )
        .into_any_element()
}

fn project_home_metadata(model: Option<&ProjectHomeModel>, theme: &Theme) -> impl IntoElement {
    let mut metadata = h_flex()
        .gap(px(spacing::MD))
        .flex_wrap()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted);
    if let Some(model) = model {
        match &model.metadata {
            ProjectHomeSection::Ready(_) => match model.project_root() {
                Some(root) => {
                    let path = root.display().to_string();
                    let folder_name = root
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(&path)
                        .to_owned();
                    let tooltip_path = path.clone();
                    metadata = metadata.child(
                        h_flex()
                            .id("project-home-path")
                            .gap(px(spacing::XXXS))
                            .tooltip(move |window, cx| {
                                Tooltip::new(tooltip_path.clone()).build(window, cx)
                            })
                            .child(Icon::new(IconName::Folder).size(px(ICON_SIZE)))
                            .child(folder_name),
                    );
                }
                None => metadata = metadata.child("Folder not set"),
            },
            ProjectHomeSection::Loading => metadata = metadata.child("Loading folder"),
            ProjectHomeSection::Failed(error) => {
                metadata = metadata.child(project_load_error_label(error));
            }
        }
        match &model.seats {
            ProjectHomeSection::Ready(seats) => {
                let (working, idle) = seats.iter().fold((0, 0), |(working, idle), seat| {
                    match home_seat_status(seat) {
                        AppSeatStatus::Running => (working + 1, idle),
                        AppSeatStatus::Idle => (working, idle + 1),
                        _ => (working, idle),
                    }
                });
                metadata = metadata.child(seat_state_summary(working, idle, theme));
            }
            ProjectHomeSection::Loading => metadata = metadata.child("Loading seats"),
            ProjectHomeSection::Failed(_) => metadata = metadata.child("Seat count unavailable"),
        }
        if model.cost.coverage != ProjectCostCoverage::Unknown {
            metadata = metadata.child(
                h_flex()
                    .gap(px(spacing::XXXS))
                    .child(Icon::new(IconName::ChartPie).size(px(ICON_SIZE)))
                    .child(project_cost_label(model)),
            );
        }
    }
    metadata
}

fn project_home_header(
    project_name: &str,
    model: Option<&ProjectHomeModel>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    new_work_shortcut: Option<String>,
) -> impl IntoElement {
    let metadata = project_home_metadata(model, theme);
    let weak = shell.clone();
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(spacing::XS))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(spacing::MD))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(PAGE_TITLE_SIZE))
                        .line_height(px(PAGE_TITLE_LINE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(project_name.to_owned()),
                )
                .child(
                    h_flex()
                        .tab_group()
                        .items_center()
                        .gap(px(spacing::XS))
                        .child(
                            Button::new("project-home-routines")
                                .label("Routines")
                                .small()
                                .ghost()
                                .tab_stop(true)
                                .h(px(CONTROL_HEIGHT))
                                .rounded(px(CONTROL_RADIUS))
                                .on_click({
                                    let weak = weak.clone();
                                    move |_, window, cx| {
                                        let _ = weak.update(cx, |shell, cx| {
                                            shell.open_routines(window, cx);
                                        });
                                    }
                                }),
                        )
                        .child(
                            Button::new("project-home-new-work")
                                .label("New work")
                                .small()
                                .primary()
                                .h(px(CONTROL_HEIGHT))
                                .rounded(px(CONTROL_RADIUS))
                                .when_some(
                                    new_work_shortcut
                                        .and_then(|shortcut| Keystroke::parse(&shortcut).ok()),
                                    |button, shortcut| button.child(Kbd::new(shortcut)),
                                )
                                .on_click(move |_, window, cx| {
                                    let _ = weak
                                        .update(cx, |shell, cx| shell.open_new_work(window, cx));
                                }),
                        ),
                ),
        )
        .child(metadata)
}

fn home_seat_status(seat: &crate::project_home::ProjectHomeSeat) -> AppSeatStatus {
    crate::fixtures::app_seat_status_for_view(&seat.view)
}

fn seat_state_summary(working: usize, idle: usize, theme: &Theme) -> impl IntoElement {
    h_flex()
        .gap(px(spacing::XXXS))
        .items_center()
        .child(
            h_flex()
                .gap(px(spacing::ICON_GAP))
                .items_center()
                .child(status_dot(AppSeatStatus::Running, theme))
                .child(format!("{working} working")),
        )
        .child("·")
        .child(
            h_flex()
                .gap(px(spacing::ICON_GAP))
                .items_center()
                .child(status_dot(AppSeatStatus::Idle, theme))
                .child(format!("{idle} idle")),
        )
}

pub(super) fn project_home_activity_label(activity: hull_core::LastActivity) -> String {
    match activity {
        hull_core::LastActivity::At(at) => format!(
            "Idle since {}",
            at.as_utc().with_timezone(&chrono::Local).format("%H:%M")
        ),
        hull_core::LastActivity::NeverActive => "Not started yet".to_owned(),
        hull_core::LastActivity::Unknown => String::new(),
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "Composes independent project sections into one ordered view."
)]
fn project_home_sections(
    model: &ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
    let mut sections = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP));
    let needs_you = match &model.needs_you {
        ProjectHomeSection::Ready(needs_you) => Some(needs_you),
        _ => None,
    };
    if let Some(needs_you) = needs_you {
        let visible_rows = needs_you
            .rows
            .iter()
            .filter(|row| !model.snoozed.contains(&row.decision.request.id))
            .collect::<Vec<_>>();
        if visible_rows.is_empty() {
            sections = sections.child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Nothing needs you"),
            );
        } else {
            let mut rows = div()
                .flex()
                .flex_col()
                .w_full()
                .border_1()
                .border_color(theme.border)
                .rounded(px(SURFACE_RADIUS))
                .overflow_hidden();
            for (index, row) in visible_rows.iter().enumerate() {
                let title = row.decision.request.question.clone();
                let requester = row.requester_name.as_deref().unwrap_or("A seat").to_owned();
                let waiting = waiting_time_label(row.waiting_seconds);
                let decision_id = row.decision.request.id;
                let group_id = format!("project-home-needs-row-{index}");
                let weak = shell.clone();
                let weak_answer = shell.clone();
                let weak_snooze = shell.clone();
                let focus_handle = window
                    .use_keyed_state(("project-home-needs-you", index), cx, |_, cx| {
                        cx.focus_handle()
                    })
                    .read(cx)
                    .clone();
                rows = rows.child(
                    h_flex()
                        .group(group_id.clone())
                        .track_focus(&focus_handle)
                        .tab_stop(false)
                        .w_full()
                        .h(px(PROJECT_HOME_DECISION_ROW_HEIGHT))
                        .items_center()
                        .gap(px(spacing::XS))
                        .px(px(spacing::MD))
                        .border_1()
                        .border_color(theme.border)
                        .when(index > 0, |this| {
                            this.border_t_1().border_color(theme.border)
                        })
                        .when(focus_handle.contains_focused(window, cx), |style| {
                            style.border_color(theme.focus)
                        })
                        .child(
                            Button::new(("project-home-needs-you", index))
                                .focus_ring(false)
                                .text()
                                .h_full()
                                .flex_1()
                                .min_w_0()
                                .px(px(0.))
                                .justify_start()
                                .accessibility_label(format!("Open decision: {title}"))
                                .child(
                                    h_flex().w_full().min_w_0().gap(px(spacing::SM)).child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(spacing::XXXS))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(BODY_SIZE))
                                                    .child(title),
                                            )
                                            .child(
                                                h_flex()
                                                    .gap(px(spacing::XS))
                                                    .text_size(px(META_SIZE))
                                                    .text_color(theme.text_muted)
                                                    .child(requester)
                                                    .child("·")
                                                    .child(waiting),
                                            ),
                                    ),
                                )
                                .on_click(move |_, window, cx| {
                                    let _ = weak.update(cx, |shell, cx| {
                                        shell.open_inbox_decision(decision_id, window, cx);
                                    });
                                }),
                        )
                        .child(
                            Button::new(("project-home-answer", index))
                                .label("Answer")
                                .ghost()
                                .h(px(CONTROL_HEIGHT_SM))
                                .opacity(0.)
                                .group_hover(group_id.clone(), |style| style.opacity(1.))
                                .focus(|style| style.opacity(1.))
                                .on_click(move |_, window, cx| {
                                    let _ = weak_answer.update(cx, |shell, cx| {
                                        shell.open_inbox_decision(decision_id, window, cx);
                                    });
                                }),
                        )
                        .child(
                            Button::new(("project-home-snooze", index))
                                .label("Snooze")
                                .ghost()
                                .h(px(CONTROL_HEIGHT_SM))
                                .opacity(0.)
                                .group_hover(group_id, |style| style.opacity(1.))
                                .focus(|style| style.opacity(1.))
                                .on_click(move |_, _, cx| {
                                    let _ = weak_snooze.update(cx, |shell, cx| {
                                        if let Some(home) = shell.project_home.as_mut() {
                                            home.snoozed.insert(decision_id);
                                        }
                                        cx.notify();
                                    });
                                }),
                        ),
                );
            }
            if needs_you.next.is_some() {
                let weak = shell.clone();
                rows = rows.child(
                    Button::new("project-home-more-decisions")
                        .label("See all in Inbox")
                        .ghost()
                        .on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                shell.destination = AppDestination::Inbox;
                                shell.initialize_inbox(window, cx);
                                cx.notify();
                            });
                        }),
                );
            }
            sections = sections.child(project_home_section(
                format!("Needs you · {}", visible_rows.len()),
                rows,
                theme,
            ));
        }
    }
    match &model.needs_you {
        ProjectHomeSection::Ready(_) => {}
        ProjectHomeSection::Loading => {
            sections = sections.child(project_home_loading_section("Needs you", theme));
        }
        ProjectHomeSection::Failed(error) => {
            sections = sections.child(project_home_error_section("Needs you", error, theme, shell));
        }
    }

    sections = sections.child(project_home_active_work(model, theme, shell));

    match &model.seats {
        ProjectHomeSection::Ready(seats) if !seats.is_empty() => {
            let mut list = div()
                .w_full()
                .flex()
                .flex_col()
                .border_1()
                .border_color(theme.border)
                .rounded(px(SURFACE_RADIUS))
                .overflow_hidden();
            for (index, seat) in seats.iter().enumerate() {
                let has_task = matches!(
                    &seat.view.current_task,
                    hull_core::ViewAvailability::Available(Some(_))
                );
                let task = match &seat.view.current_task {
                    hull_core::ViewAvailability::Available(Some(task)) => task.title.clone(),
                    _ => project_home_activity_label(seat.view.last_activity),
                };
                let seat_id = seat.view.seat.to_string();
                let status_chip_id = format!("project-home-seat-status-{seat_id}");
                let seat_id_value = seat.view.seat;
                let status = home_seat_status(seat);
                let live_age = if status == AppSeatStatus::Running {
                    match seat.view.last_activity {
                        hull_core::LastActivity::At(at) => {
                            let elapsed_seconds = chrono::Utc::now()
                                .signed_duration_since(at.as_utc())
                                .num_seconds();
                            Some(active_time_label(elapsed_seconds))
                        }
                        hull_core::LastActivity::NeverActive | hull_core::LastActivity::Unknown => {
                            None
                        }
                    }
                } else {
                    None
                };
                let role = seat.role.as_deref().unwrap_or("Seat").to_owned();
                let weak = shell.clone();
                let weak_message = shell.clone();
                let group_id = format!("project-home-seat-row-{index}");
                list = list.child(
                    h_flex()
                        .group(group_id.clone())
                        .h(px(PROJECT_HOME_ROW_HEIGHT))
                        .w_full()
                        .px(px(spacing::MD))
                        .when(index > 0, |this| {
                            this.border_t_1().border_color(theme.border)
                        })
                        .items_center()
                        .gap(px(spacing::XS))
                        .child(
                            Button::new(("project-home-seat", index))
                                .text()
                                .h_full()
                                .flex_1()
                                .min_w_0()
                                .px(px(0.))
                                .justify_start()
                                .accessibility_label(format!(
                                    "{}: {}, {role}, {}",
                                    seat.view.display_name,
                                    if has_task {
                                        &task
                                    } else {
                                        "Idle or not started"
                                    },
                                    status.label()
                                ))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .gap(px(spacing::SM))
                                        .child(status_chip(status, status_chip_id, theme))
                                        .child(
                                            div()
                                                .max_w(px(160.))
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(BODY_SIZE))
                                                .child(seat.view.display_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .max_w(px(100.))
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(META_SIZE))
                                                .text_color(theme.text_muted)
                                                .child(role),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(BODY_SIZE))
                                                .text_color(theme.text_muted)
                                                .child(task),
                                        )
                                        .when_some(live_age, |row, age| {
                                            row.child(
                                                div()
                                                    .flex_none()
                                                    .text_size(px(META_SIZE))
                                                    .text_color(theme.text_faint)
                                                    .child(age),
                                            )
                                        }),
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = weak.update(cx, |shell, cx| {
                                        if let Some(index) = shell
                                            .snapshot
                                            .seats
                                            .iter()
                                            .position(|seat| seat.id == seat_id)
                                        {
                                            shell.selected_index = Some(index);
                                            shell.rail_index = index;
                                            shell.destination = AppDestination::Seats;
                                        }
                                        cx.notify();
                                    });
                                }),
                        )
                        .when(status == AppSeatStatus::Idle, |row| {
                            row.child(
                                Button::new(("project-home-message", index))
                                    .label("Message")
                                    .ghost()
                                    .h(px(CONTROL_HEIGHT_SM))
                                    .opacity(0.)
                                    .group_hover(group_id, |style| style.opacity(1.))
                                    .focus(|style| style.opacity(1.))
                                    .on_click(move |_, window, cx| {
                                        let _ = weak_message.update(cx, |shell, cx| {
                                            shell.open_new_work_for_seat(seat_id_value, window, cx);
                                        });
                                    }),
                            )
                        }),
                );
            }
            sections = sections.child(project_home_section("Seats", list, theme));
        }
        ProjectHomeSection::Loading => {
            sections = sections.child(project_home_loading_section("Seats", theme));
        }
        ProjectHomeSection::Failed(error) => {
            sections = sections.child(project_home_error_section("Seats", error, theme, shell));
        }
        ProjectHomeSection::Ready(_) => {}
    }

    sections = sections.child(project_home_todos(model, theme, shell));

    sections
}

fn project_home_active_work(
    model: &ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> gpui::AnyElement {
    match &model.active_work {
        ProjectHomeSection::Loading => {
            project_home_loading_section("Active work", theme).into_any_element()
        }
        ProjectHomeSection::Failed(error) => {
            project_home_error_section("Active work", error, theme, shell).into_any_element()
        }
        ProjectHomeSection::Ready(snapshot) if snapshot.items.is_empty() => project_home_section(
            "Active work",
            div()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child("Nothing active right now"),
            theme,
        )
        .into_any_element(),
        ProjectHomeSection::Ready(snapshot) => {
            let mut list = div()
                .w_full()
                .flex()
                .flex_col()
                .border_1()
                .border_color(theme.border)
                .rounded(px(SURFACE_RADIUS))
                .overflow_hidden();
            for (index, item) in snapshot.items.iter().enumerate() {
                let scope = active_work_scope_label(item, model);
                let pending = pending_obligations_label(&item.pending_obligations);
                let running = running_seats_label(&item.current_running_seat_ids);
                let title = item.title.clone();
                list = list.child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(px(spacing::SM))
                        .px(px(spacing::MD))
                        .py(px(spacing::SM))
                        .when(index > 0, |row| row.border_t_1().border_color(theme.border))
                        .child(
                            div()
                                .mt(px(spacing::XS))
                                .size(px(spacing::SM))
                                .rounded(px(SURFACE_RADIUS))
                                .bg(theme.text_muted),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(spacing::XXXS))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(spacing::SM))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(BODY_SIZE))
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(META_SIZE))
                                                .text_color(theme.text_muted)
                                                .child("Active"),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .flex_wrap()
                                        .gap(px(spacing::XS))
                                        .text_size(px(META_SIZE))
                                        .text_color(theme.text_muted)
                                        .child(scope)
                                        .child("·")
                                        .child(pending)
                                        .child("·")
                                        .child(running),
                                ),
                        ),
                );
            }
            let mut content = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .child(list);
            if snapshot.has_more {
                content = content.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("More active work is available."),
                );
            }
            project_home_section("Active work", content, theme).into_any_element()
        }
    }
}

fn active_work_scope_label(
    item: &hull_runtime::ProjectActiveWorkItem,
    model: &ProjectHomeModel,
) -> String {
    let scope = match &item.scope {
        hull_core::ViewAvailability::Available(scope) => scope,
        hull_core::ViewAvailability::Unknown => return "Scope unknown".to_owned(),
        hull_core::ViewAvailability::Unavailable => return "Scope unavailable".to_owned(),
        hull_core::ViewAvailability::Unsupported => return "Scope not supported".to_owned(),
    };
    if scope.project() != model.project {
        return "Scope unknown".to_owned();
    }
    let ProjectHomeSection::Ready(missions) = &model.mission_tree else {
        return scope_kind_label(scope);
    };
    if missions.project != model.project {
        return scope_kind_label(scope);
    }
    match (scope.mission(), scope.slice()) {
        (Some(mission_id), Some(slice_id)) => missions
            .missions
            .iter()
            .find(|mission| mission.id == mission_id)
            .and_then(|mission| {
                mission
                    .slices
                    .iter()
                    .find(|slice| slice.id == slice_id)
                    .map(|slice| format!("{} · {}", mission.name, slice.name))
            })
            .unwrap_or_else(|| "Slice scope recorded".to_owned()),
        (Some(mission_id), None) => missions
            .missions
            .iter()
            .find(|mission| mission.id == mission_id)
            .map(|mission| mission.name.clone())
            .unwrap_or_else(|| "Mission scope recorded".to_owned()),
        (None, None) => "Project scope".to_owned(),
        (None, Some(_)) => "Scope unknown".to_owned(),
    }
}

fn scope_kind_label(scope: &hull_core::Scope) -> String {
    match (scope.mission(), scope.slice()) {
        (Some(_), Some(_)) => "Slice scope recorded".to_owned(),
        (Some(_), None) => "Mission scope recorded".to_owned(),
        (None, None) => "Project scope".to_owned(),
        (None, Some(_)) => "Scope unknown".to_owned(),
    }
}

fn pending_obligations_label(
    availability: &hull_core::ViewAvailability<hull_runtime::PendingWorkObligations>,
) -> String {
    match availability {
        hull_core::ViewAvailability::Available(pending) if pending.count == 0 => {
            "No pending obligations".to_owned()
        }
        hull_core::ViewAvailability::Available(pending) => format!(
            "{} pending {}",
            pending.count,
            if pending.count == 1 {
                "obligation"
            } else {
                "obligations"
            }
        ),
        hull_core::ViewAvailability::Unknown => "Pending obligations unknown".to_owned(),
        hull_core::ViewAvailability::Unavailable => "Pending obligations unavailable".to_owned(),
        hull_core::ViewAvailability::Unsupported => "Pending obligations not supported".to_owned(),
    }
}

fn running_seats_label(
    availability: &hull_core::ViewAvailability<Vec<hull_core::SeatId>>,
) -> String {
    match availability {
        hull_core::ViewAvailability::Available(seats) if seats.is_empty() => {
            "No running seats".to_owned()
        }
        hull_core::ViewAvailability::Available(seats) => format!(
            "{} running {}",
            seats.len(),
            if seats.len() == 1 { "seat" } else { "seats" }
        ),
        hull_core::ViewAvailability::Unknown => "Running seats unknown".to_owned(),
        hull_core::ViewAvailability::Unavailable => "Running seats unavailable".to_owned(),
        hull_core::ViewAvailability::Unsupported => "Running seat status not supported".to_owned(),
    }
}

fn project_home_todos(
    model: &ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> gpui::AnyElement {
    match &model.todo_plans {
        ProjectHomeSection::Loading => {
            project_home_loading_section("Seat plans", theme).into_any_element()
        }
        ProjectHomeSection::Failed(error) => {
            project_home_error_section("Seat plans", error, theme, shell).into_any_element()
        }
        ProjectHomeSection::Ready(plans)
            if plans.iter().all(|todo| match &todo.plan {
                Ok(plan) => plan.items.is_empty(),
                Err(_) => false,
            }) =>
        {
            div().into_any_element()
        }
        ProjectHomeSection::Ready(plans) => {
            let has_failed_plan = plans.iter().any(|todo| todo.plan.is_err());
            let plans = plans
                .iter()
                .filter(|todo| match &todo.plan {
                    Ok(plan) => !plan.items.is_empty(),
                    Err(_) => false,
                })
                .collect::<Vec<_>>();
            let mut list = div()
                .w_full()
                .flex()
                .flex_col()
                .border_1()
                .border_color(theme.border)
                .rounded(px(SURFACE_RADIUS))
                .overflow_hidden();
            for (index, plan) in plans.iter().enumerate() {
                if let Ok(todo_plan) = &plan.plan {
                    list = list.child(project_home_seat_plan_row(
                        plan,
                        todo_plan,
                        index,
                        match &model.seats {
                            ProjectHomeSection::Ready(seats) => {
                                seats.iter().find(|seat| seat.view.seat == plan.seat)
                            }
                            _ => None,
                        },
                        theme,
                        shell,
                    ));
                }
            }
            if has_failed_plan {
                list = list.child(project_home_plan_retry_row(!plans.is_empty(), theme, shell));
            }
            project_home_section("Seat plans", list, theme).into_any_element()
        }
    }
}

fn project_home_seat_plan_row(
    plan: &runtime_data::ProjectHomeTodo,
    todo_plan: &hull_core::TodoPlan,
    index: usize,
    seat: Option<&crate::project_home::ProjectHomeSeat>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let seat_id = plan.seat.to_string();
    let status_chip_id = format!("project-home-plan-status-{seat_id}");
    let weak = shell.clone();
    let status = seat.map_or(AppSeatStatus::Idle, home_seat_status);
    div()
        .w_full()
        .h(px(PROJECT_HOME_ROW_HEIGHT))
        .px(px(spacing::MD))
        .when(index > 0, |this| {
            this.border_t_1().border_color(theme.border)
        })
        .child(
            Button::new(("project-home-seat-plan", index))
                .text()
                .h_full()
                .w_full()
                .min_w_0()
                .px(px(0.))
                .justify_start()
                .accessibility_label(format!("Open {} work plan", plan.seat_name))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(spacing::SM))
                        .child(status_chip(status, status_chip_id, theme))
                        .child(
                            div()
                                .max_w(px(160.))
                                .min_w_0()
                                .truncate()
                                .flex_none()
                                .text_size(px(BODY_SIZE))
                                .font_weight(FontWeight::MEDIUM)
                                .child(plan.seat_name.clone()),
                        )
                        .child(
                            div()
                                .max_w(px(100.))
                                .min_w_0()
                                .truncate()
                                .flex_none()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child(crate::seat_todo_view::plan_summary(todo_plan)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child(
                                    todo_plan
                                        .items
                                        .iter()
                                        .find(|item| {
                                            matches!(item.status, hull_core::TodoStatus::InProgress)
                                        })
                                        .map_or_else(
                                            || "No current step".to_owned(),
                                            |item| item.title.clone(),
                                        ),
                                ),
                        ),
                )
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(index) = shell
                            .snapshot
                            .seats
                            .iter()
                            .position(|seat| seat.id == seat_id)
                        {
                            shell.selected_index = Some(index);
                            shell.rail_index = index;
                            shell.destination = AppDestination::Seats;
                        }
                        cx.notify();
                    });
                }),
        )
}

fn project_home_plan_retry_row(
    has_visible_plans: bool,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let weak = shell.clone();
    h_flex()
        .w_full()
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .when(has_visible_plans, |this| {
            this.border_t_1().border_color(theme.border)
        })
        .items_center()
        .justify_between()
        .text_size(px(META_SIZE))
        .text_color(theme.status_error)
        .child("Some seat plans couldn't be read")
        .child(
            Button::new("retry-seat-plans")
                .label("Retry")
                .small()
                .ghost()
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, AppShell::request_project_home_load);
                }),
        )
}

fn project_home_section(
    title: impl Into<gpui::SharedString> + 'static,
    content: impl IntoElement,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(spacing::XS))
        .child(project_home_section_heading(title, theme))
        .child(content)
}

fn project_home_section_heading(
    title: impl Into<gpui::SharedString> + 'static,
    theme: &Theme,
) -> impl IntoElement {
    h_flex()
        .gap(px(spacing::XS))
        .text_size(px(META_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .child(title.into())
}

fn project_home_loading_section(title: &'static str, theme: &Theme) -> impl IntoElement {
    project_home_section(
        title,
        div()
            .h(px(PROJECT_HOME_ROW_HEIGHT))
            .w(px(180.))
            .rounded(px(CONTROL_RADIUS))
            .bg(theme.hover),
        theme,
    )
}

fn project_home_error_section(
    title: &'static str,
    error: &ProjectLoadError,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let weak = shell.clone();
    project_home_section(
        title,
        h_flex()
            .gap(px(spacing::XS))
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(project_load_error_label(error))
            .child(
                Button::new("retry-project-home")
                    .label("Retry")
                    .small()
                    .ghost()
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, AppShell::request_project_home_load);
                    }),
            ),
        theme,
    )
}

fn project_load_error_label(error: &ProjectLoadError) -> &'static str {
    match error {
        ProjectLoadError::Busy => "Project data is busy",
        ProjectLoadError::Runtime(_) | ProjectLoadError::TaskFailed(_) => {
            "Couldn't load project data"
        }
        ProjectLoadError::ExecutorStopped => "Project data service stopped",
    }
}

fn project_cost_label(model: &ProjectHomeModel) -> String {
    if model.cost.coverage == ProjectCostCoverage::Unknown {
        return "Cost unknown".to_owned();
    }
    let totals = model
        .cost
        .amounts
        .iter()
        .map(|amount| {
            format!(
                "{} {}.{:02}",
                amount.currency.as_str(),
                amount.micros / 1_000_000,
                (amount.micros % 1_000_000) / 10_000
            )
        })
        .collect::<Vec<_>>();
    if totals.is_empty() {
        return "Cost $0.00".to_owned();
    }
    let prefix = if model.cost.coverage == ProjectCostCoverage::Partial {
        "At least "
    } else {
        ""
    };
    format!("{prefix}{}", totals.join(" · "))
}
