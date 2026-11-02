use super::project_home_age::{active_time_label, waiting_time_label};
use super::*;
use crate::components::status_chip;
use gpui_component::FocusableExt;

pub(super) fn project_home_view(
    model: Option<&ProjectHomeModel>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    main_content_focus: &gpui::FocusHandle,
    project_home_title_focus: &gpui::FocusHandle,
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
            project_home_title_focus,
        ));
    if let Some(model) = model {
        content = content.child(project_home_sections(
            model,
            theme,
            shell,
            main_content_focus,
            window,
            cx,
        ));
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
        let mut content = content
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
            );
        if scope.slice().is_none() {
            content = content.child(mission_usage_header(model, scope, theme, shell));
            if let Some(slices) =
                super::project_scope_slices::project_scope_slices(model, scope, theme, shell)
            {
                content = content.child(slices);
            }
        }
        content.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Scoped work items and decision details are not available yet."),
        )
    } else {
        let content = content.child(
            div()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child(unresolved_message),
        );
        if scope.slice().is_none() {
            content.child(mission_usage_header(model, scope, theme, shell))
        } else {
            content
        }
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

fn mission_usage_header(
    model: Option<&ProjectHomeModel>,
    scope: hull_core::Scope,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> gpui::AnyElement {
    let usage = model
        .filter(|model| {
            model.project == scope.project() && model.mission_usage_mission == scope.mission()
        })
        .map(|model| &model.mission_usage);
    let (cost_content, token_line, show_retry) = match usage {
        Some(ProjectHomeSection::Ready(usage)) => {
            let summary = crate::project_home::mission_usage_summary(usage);
            (
                summary.cost_line.into_any_element(),
                summary.token_line,
                false,
            )
        }
        Some(ProjectHomeSection::Failed(_)) => {
            ("Cost unavailable".into_any_element(), " ".to_owned(), true)
        }
        Some(ProjectHomeSection::Loading) | None => (
            "Loading cost…".into_any_element(),
            "Loading tokens…".to_owned(),
            false,
        ),
    };
    let tooltip_cost = h_flex()
        .id("mission-usage-cost")
        .items_center()
        .min_h(px(CONTROL_HEIGHT_SM))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .tooltip(|window, cx| {
            Tooltip::new("Includes this mission and its slices.").build(window, cx)
        })
        .child(cost_content);
    let cost_row = if show_retry {
        let weak = shell.clone();
        h_flex()
            .items_center()
            .gap(px(spacing::XXS))
            .child(tooltip_cost)
            .child(
                Button::new("mission-usage-retry")
                    .label("Retry")
                    .small()
                    .ghost()
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |shell, cx| {
                            shell.refresh_selected_mission_usage(cx);
                        });
                    }),
            )
            .into_any_element()
    } else {
        tooltip_cost.into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::XXS))
        .child(cost_row)
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(token_line),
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
                            .gap(px(spacing::XXS))
                            .tooltip(move |window, cx| {
                                Tooltip::new(tooltip_path.clone()).build(window, cx)
                            })
                            .child(Icon::new(IconName::Folder).size(px(ICON_SIZE)))
                            .child(
                                div()
                                    .text_color(if model.root_recovery_issue.is_some() {
                                        theme.status_waiting
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(folder_name),
                            ),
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
                if project_seat_activity_recorded_but_unconfirmed(model, seats) {
                    metadata =
                        metadata.child("Seat activity is recorded. Live status is unconfirmed.");
                } else if seats
                    .iter()
                    .any(|seat| home_seat_status(seat) == AppSeatStatus::Unknown)
                {
                    metadata = metadata.child("Seat status is unconfirmed.");
                } else {
                    let (working, idle) = seats.iter().fold((0, 0), |(working, idle), seat| {
                        match home_seat_status(seat) {
                            AppSeatStatus::Running => (working + 1, idle),
                            AppSeatStatus::Idle => (working, idle + 1),
                            _ => (working, idle),
                        }
                    });
                    metadata = metadata.child(seat_state_summary(working, idle, theme));
                }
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
        if let Some(issue) = model.recovery_issue {
            metadata = metadata.child(issue.wake_admission_message());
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
    project_home_title_focus: &gpui::FocusHandle,
) -> impl IntoElement {
    let metadata = project_home_metadata(model, theme);
    let root_recovery = model.and_then(|model| {
        super::project_root_recovery::project_root_recovery_notice(model, theme, shell)
    });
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
                        .id("project-home-title")
                        .min_w_0()
                        .truncate()
                        .track_focus(project_home_title_focus)
                        .tab_stop(true)
                        .focusable()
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
        .when_some(root_recovery, gpui::ParentElement::child)
}

fn home_seat_status(seat: &crate::project_home::ProjectHomeSeat) -> AppSeatStatus {
    crate::fixtures::app_seat_status_for_view(&seat.view)
}

fn seat_has_recorded_unconfirmed_run(seat: &crate::project_home::ProjectHomeSeat) -> bool {
    matches!(
        seat.view.current_run,
        hull_core::ViewAvailability::Available(Some(_))
    ) && seat.view.delivery.execution != hull_core::ExecutionState::Active
}

fn project_seat_activity_recorded_but_unconfirmed(
    model: &ProjectHomeModel,
    seats: &[crate::project_home::ProjectHomeSeat],
) -> bool {
    model.folder_issue.is_some()
        || model.recovery_issue.is_some()
        || seats.iter().any(seat_has_recorded_unconfirmed_run)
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
    main_content_focus: &gpui::FocusHandle,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
    let mut sections = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP));
    if let Some(recovery) = super::project_lead_recovery::project_lead_recovery(model, theme, shell)
    {
        sections = sections.child(recovery);
    }
    let needs_you = match &model.needs_you {
        ProjectHomeSection::Ready(needs_you) => Some(needs_you),
        _ => None,
    };
    let project = model.project;
    if let Some(needs_you) = needs_you {
        let visible_rows = model.visible_needs_you_rows().unwrap_or_default();
        if visible_rows.is_empty() {
            let has_more = needs_you.next.is_some();
            let message = if has_more {
                "No visible decisions on this page"
            } else {
                "No unsnoozed decisions need your attention"
            };
            let mut empty = div()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child(message);
            if has_more {
                let weak = shell.clone();
                empty = empty.child(
                    Button::new("project-home-more-decisions-empty")
                        .label("See all in Inbox")
                        .ghost()
                        .on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                shell.enter_project_inbox(project, window, cx);
                                cx.notify();
                            });
                        }),
                );
            }
            let heading = if has_more {
                "Needs you".to_owned()
            } else {
                format!("Needs you · {}", visible_rows.len())
            };
            sections = sections.child(project_home_section(heading, empty, theme));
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
                let project = row.decision.request.scope.project();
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
                                        shell.open_inbox_decision(project, decision_id, window, cx);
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
                                        shell.open_inbox_decision(project, decision_id, window, cx);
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
                                        shell.session_snoozed_decisions.insert(decision_id);
                                        shell.session_snooze_undo = Some(decision_id);
                                        if let Some(home) = shell.project_home.as_mut() {
                                            home.snoozed
                                                .clone_from(&shell.session_snoozed_decisions);
                                        }
                                        shell.refresh_inbox_count(cx);
                                        if let Some(inbox) = shell.inbox.clone() {
                                            inbox.update(cx, |inbox, cx| {
                                                inbox.snooze_from_project_home(decision_id, cx);
                                            });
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
                                shell.enter_project_inbox(project, window, cx);
                                cx.notify();
                            });
                        }),
                );
            }
            let heading = if needs_you.next.is_none() {
                format!("Needs you · {}", visible_rows.len())
            } else {
                "Needs you".to_owned()
            };
            sections = sections.child(project_home_section(heading, rows, theme));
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

    sections = sections
        .child(super::project_active_work_rendering::project_home_active_work(model, theme, shell));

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
                let mut task = match &seat.view.current_task {
                    hull_core::ViewAvailability::Available(Some(task)) => task.title.clone(),
                    _ => project_home_activity_label(seat.view.last_activity),
                };
                let seat_id = seat.view.seat.to_string();
                let status_chip_id = format!("project-home-seat-status-{seat_id}");
                let seat_id_value = seat.view.seat;
                let status = home_seat_status(seat);
                let recorded_run = seat_has_recorded_unconfirmed_run(seat);
                let status_unconfirmed =
                    model.folder_issue.is_some() || model.recovery_issue.is_some() || recorded_run;
                if has_task && status_unconfirmed {
                    task = format!("Recorded task: {task}");
                }
                let displayed_status = if status_unconfirmed {
                    AppSeatStatus::Unknown
                } else {
                    status
                };
                let live_age = if status == AppSeatStatus::Running && !status_unconfirmed {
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
                                    if status_unconfirmed {
                                        if has_task {
                                            &task
                                        } else {
                                            "Activity not confirmed"
                                        }
                                    } else if has_task {
                                        &task
                                    } else {
                                        "Idle or not started"
                                    },
                                    if recorded_run {
                                        "Run state recorded as running; live execution unconfirmed"
                                    } else if status_unconfirmed {
                                        "Seat status recorded; live status unconfirmed"
                                    } else {
                                        status.label()
                                    }
                                ))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .gap(px(spacing::SM))
                                        .child(status_chip(displayed_status, status_chip_id, theme))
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
                                            shell.set_destination(AppDestination::Seats, cx);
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

    sections = sections.child(
        super::project_recently_done_rendering::project_home_recently_done(
            model,
            theme,
            shell,
            main_content_focus,
            window,
            cx,
        ),
    );

    sections = sections.child(project_home_todos(model, theme, shell));

    sections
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
                                .max_w(px(190.))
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
                            shell.set_destination(AppDestination::Seats, cx);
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

pub(super) fn project_home_section(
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

pub(super) fn project_home_loading_section(title: &'static str, theme: &Theme) -> impl IntoElement {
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

pub(super) fn project_home_error_section(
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
