use super::project_home_age::waiting_time_label;
use super::*;
use crate::components::{page_title, section_heading};
use gpui_component::FocusableExt;

pub(super) struct ProjectHomeViewInput<'a> {
    pub(super) model: Option<&'a ProjectHomeModel>,
    pub(super) fallback_project_name: Option<&'a str>,
    pub(super) sidebar_has_needs_you_rows: bool,
    pub(super) project_id: Option<ProjectId>,
}

pub(super) fn project_home_view(
    input: &ProjectHomeViewInput<'_>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    project_home_title_focus: &gpui::FocusHandle,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> gpui::AnyElement {
    let ProjectHomeViewInput {
        model,
        fallback_project_name,
        sidebar_has_needs_you_rows,
        project_id,
    } = *input;
    let project_name = model
        .map(ProjectHomeModel::project_name)
        .or(fallback_project_name)
        .unwrap_or("Project");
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
            project_id,
            model,
            theme,
            shell,
            new_work_shortcut,
            project_home_title_focus,
        ));
    if let Some(model) = model {
        content = content.child(project_home_sections(
            model,
            sidebar_has_needs_you_rows,
            theme,
            shell,
            window,
            cx,
        ));
    } else {
        content = content
            .child(super::widgets::loading_section_placeholder(
                "Active work",
                theme,
                3,
                None,
            ))
            .child(project_home_needs_you_loading_section(theme));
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
    window: &mut Window,
    cx: &mut Context<AppShell>,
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
                    Some(slice.name.as_str())
                } else {
                    Some(mission.name.as_str())
                }
            }
            _ => None,
        });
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
    content = if let Some(name) = resolved {
        let mut content = content
            .child(page_title(name.to_owned()))
            .child(project_scope_waiting_summary(model, scope, theme));
        if scope.slice().is_none() {
            content = content.child(mission_usage_header(model, scope, theme, shell));
            if let Some(slices) =
                super::project_scope_slices::project_scope_slices(model, scope, theme, shell)
            {
                content = content.child(slices);
            }
        }
        content.child(project_scope_sections(
            model, scope, theme, shell, window, cx,
        ))
    } else {
        match model {
            None => content.child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Loading mission details…"),
            ),
            Some(model) => match &model.mission_tree {
                ProjectHomeSection::Loading => content.child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("Loading mission details…"),
                ),
                ProjectHomeSection::Failed(_) => {
                    content.child(project_scope_mission_error(theme, shell))
                }
                ProjectHomeSection::Ready(_) => content.child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("This mission or slice is no longer available."),
                ),
            },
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

fn project_scope_waiting_summary(
    model: Option<&ProjectHomeModel>,
    scope: hull_core::Scope,
    theme: &Theme,
) -> impl IntoElement {
    let summary = match model
        .filter(|model| model.project == scope.project())
        .and_then(|model| {
            model
                .visible_needs_you_rows_in_scope(Some(scope))
                .map(|rows| (rows.len(), matches!(&model.needs_you, ProjectHomeSection::Ready(page) if page.next.is_some())))
        }) {
        Some((count, true)) if count == 0 => "More decisions in Inbox".to_owned(),
        Some((count, true)) => format!("At least {count} waiting on you"),
        Some((count, false)) => format!("{count} waiting on you"),
        None => match model.map(|model| &model.needs_you) {
            Some(ProjectHomeSection::Failed(_)) => "Decisions unavailable".to_owned(),
            Some(ProjectHomeSection::Loading) | None => "Loading decisions…".to_owned(),
            Some(ProjectHomeSection::Ready(page)) if page.next.is_some() => {
                "More decisions in Inbox".to_owned()
            }
            Some(ProjectHomeSection::Ready(_)) => "0 waiting on you".to_owned(),
        },
    };
    div()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(summary)
}

fn project_scope_sections(
    model: Option<&ProjectHomeModel>,
    scope: hull_core::Scope,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> gpui::AnyElement {
    let Some(model) = model.filter(|model| model.project == scope.project()) else {
        return div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(PROJECT_HOME_SECTION_GAP))
            .child(project_home_needs_you_loading_section(theme))
            .child(project_home_loading_section("Active work", theme, 3))
            .into_any_element();
    };

    let mut sections = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP));
    let mut has_content = false;
    if let Some(needs_you) = project_home_needs_you_in_scope(model, scope, theme, shell, window, cx)
    {
        sections = sections.child(needs_you);
        has_content = true;
    }
    if let Some(active_work) =
        super::project_active_work_rendering::project_home_active_work_in_scope(
            model, scope, theme, shell,
        )
    {
        sections = sections.child(active_work);
        has_content = true;
    }
    if has_content {
        sections.into_any_element()
    } else {
        crate::components::empty_state_note("Nothing running here yet", theme).into_any_element()
    }
}

fn project_home_needs_you_in_scope(
    model: &ProjectHomeModel,
    scope: hull_core::Scope,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> Option<gpui::AnyElement> {
    let needs_you = match &model.needs_you {
        ProjectHomeSection::Loading => {
            return Some(project_home_needs_you_loading_section(theme).into_any_element());
        }
        ProjectHomeSection::Failed(_) => {
            return Some(
                project_home_error_section("Needs you", "Couldn't load this mission", theme, shell)
                    .into_any_element(),
            );
        }
        ProjectHomeSection::Ready(needs_you) => needs_you,
    };
    let all_rows = model
        .visible_needs_you_rows_in_scope(Some(scope))
        .unwrap_or_default();
    if all_rows.is_empty() && needs_you.next.is_none() {
        return None;
    }
    let visible_rows: Vec<_> = all_rows
        .iter()
        .take(if model.needs_you_expanded {
            usize::MAX
        } else {
            NEEDS_YOU_PREVIEW_COUNT
        })
        .copied()
        .collect();
    let mut rows = div().flex().flex_col().w_full();
    for (index, row) in visible_rows.iter().enumerate() {
        rows = rows.child(project_home_needs_you_row(
            row, index, model, theme, shell, window, cx,
        ));
    }

    let exact_count = model.exact_visible_needs_you_count_in_scope(Some(scope));
    let heading =
        needs_you_heading_for_page(visible_rows.len(), exact_count, model.needs_you_expanded);
    let toggle_label =
        needs_you_toggle_label(exact_count, all_rows.len(), model.needs_you_expanded);
    let has_heading_actions = toggle_label.is_some() || needs_you.next.is_some();
    let mut heading_actions = h_flex().items_center().gap(px(spacing::XS));
    if let Some(label) = toggle_label {
        let weak = shell.clone();
        heading_actions = heading_actions.child(
            Button::new("project-scope-toggle-needs-you")
                .label(label)
                .small()
                .ghost()
                .text_color(theme.accent)
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(home) = shell.project_home.as_mut() {
                            home.toggle_needs_you_expanded_in_scope(Some(scope));
                        }
                        cx.notify();
                    });
                }),
        );
    }
    if needs_you.next.is_some() {
        let weak = shell.clone();
        heading_actions = heading_actions.child(
            Button::new("project-scope-more-decisions")
                .label("See all in Inbox")
                .small()
                .ghost()
                .on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.enter_project_inbox(scope.project(), window, cx);
                        cx.notify();
                    });
                }),
        );
    }
    let trailing = has_heading_actions.then(|| heading_actions.into_any_element());
    Some(
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(spacing::XS))
            .child(section_heading(heading, trailing, theme))
            .child(project_home_raised_group(rows, theme))
            .into_any_element(),
    )
}

fn project_scope_mission_error(
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let weak = shell.clone();
    h_flex()
        .items_center()
        .gap(px(spacing::SM))
        .text_size(px(BODY_SIZE))
        .text_color(theme.status_error)
        .child("Couldn't load this mission")
        .child(
            Button::new("project-scope-retry")
                .label("Retry")
                .small()
                .ghost()
                .text_color(theme.text_muted)
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, AppShell::request_project_home_load);
                }),
        )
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
    let (usage_content, show_retry) = match usage {
        Some(ProjectHomeSection::Ready(usage)) => {
            let summary = crate::project_home::mission_usage_summary(usage);
            (summary.compact_line().into_any_element(), false)
        }
        Some(ProjectHomeSection::Failed(_)) => ("Usage unavailable".into_any_element(), true),
        Some(ProjectHomeSection::Loading) | None => ("Loading usage…".into_any_element(), false),
    };
    let tooltip_usage = h_flex()
        .id("mission-usage-summary")
        .items_center()
        .min_h(px(CONTROL_HEIGHT_SM))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .tooltip(|window, cx| {
            Tooltip::new("Includes this mission and its slices.").build(window, cx)
        })
        .child(usage_content);
    if show_retry {
        let weak = shell.clone();
        h_flex()
            .items_center()
            .gap(px(spacing::XXS))
            .child(tooltip_usage)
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
        tooltip_usage.into_any_element()
    }
}

fn project_home_metadata(
    model: Option<&ProjectHomeModel>,
    theme: &Theme,
    root_recovery_visible: bool,
) -> impl IntoElement {
    let mut properties = h_flex()
        .gap(px(spacing::MD))
        .flex_wrap()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted);
    let mut live_status_note: Option<String> = None;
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
                    properties = properties.child(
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
                None => properties = properties.child("Folder not set"),
            },
            ProjectHomeSection::Loading => properties = properties.child("Loading folder"),
            ProjectHomeSection::Failed(error) => {
                properties = properties.child(project_load_error_label(error));
            }
        }
        match &model.seats {
            ProjectHomeSection::Ready(seats) => {
                let seat_count = seats.len();
                properties = properties.child(format!(
                    "{seat_count} seat{}",
                    if seat_count == 1 { "" } else { "s" }
                ));
                if let Some((working, idle, unknown)) = project_seat_state_counts(model, seats) {
                    properties =
                        properties.child(seat_state_summary(working, idle, unknown, theme));
                } else {
                    live_status_note = Some("Live status is unconfirmed.".to_owned());
                }
            }
            ProjectHomeSection::Loading => properties = properties.child("Loading seats"),
            ProjectHomeSection::Failed(_) => {
                properties = properties.child("Seat count unavailable");
            }
        }
        properties = properties.child(
            h_flex()
                .gap(px(spacing::XXXS))
                .child(Icon::new(IconName::ChartPie).size(px(ICON_SIZE)))
                .child(project_cost_label(model)),
        );
    }
    let notice = if root_recovery_visible {
        None
    } else {
        model.and_then(|model| {
            model
                .recovery_issue
                .map(|issue| issue.wake_admission_message().to_owned())
                .or(live_status_note)
        })
    };
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(spacing::XXS))
        .child(properties)
        .when_some(notice, |header, notice| {
            header.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(notice),
            )
        })
}

fn project_home_header(
    project_name: &str,
    project_id: Option<ProjectId>,
    model: Option<&ProjectHomeModel>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    new_work_shortcut: Option<String>,
    project_home_title_focus: &gpui::FocusHandle,
) -> impl IntoElement {
    let root_recovery = model.and_then(|model| {
        super::project_root_recovery::project_root_recovery_notice(model, theme, shell)
    });
    let metadata = project_home_metadata(model, theme, root_recovery.is_some());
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
                    page_title(project_name.to_owned())
                        .id("project-home-title")
                        .min_w_0()
                        .truncate()
                        .track_focus(project_home_title_focus)
                        .tab_stop(true)
                        .focusable()
                        .on_click({
                            let weak = weak.clone();
                            move |event, window, cx| {
                                if event.click_count() != 2 {
                                    return;
                                }
                                let Some(project) = project_id else {
                                    return;
                                };
                                let _ = weak.update(cx, |shell, cx| {
                                    shell.rename_project(project, window, cx);
                                });
                            }
                        }),
                )
                .child(
                    h_flex()
                        .tab_group()
                        .items_center()
                        .gap(px(spacing::XS))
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

fn project_seat_state_counts(
    model: &ProjectHomeModel,
    seats: &[crate::project_home::ProjectHomeSeat],
) -> Option<(usize, usize, usize)> {
    if model.folder_issue.is_some() || model.recovery_issue.is_some() {
        return None;
    }
    seat_state_counts(seats.iter().map(|seat| {
        if seat_has_recorded_unconfirmed_run(seat) {
            AppSeatStatus::Unknown
        } else {
            home_seat_status(seat)
        }
    }))
}

fn seat_state_counts(
    statuses: impl IntoIterator<Item = AppSeatStatus>,
) -> Option<(usize, usize, usize)> {
    let (mut working, mut idle, mut unknown) = (0, 0, 0);
    let mut total = 0;
    for status in statuses {
        total += 1;
        match status {
            AppSeatStatus::Running => working += 1,
            AppSeatStatus::Idle => idle += 1,
            AppSeatStatus::Waiting
            | AppSeatStatus::Failed
            | AppSeatStatus::Stale
            | AppSeatStatus::Human
            | AppSeatStatus::Unknown => unknown += 1,
        }
    }
    (total == 0 || working + idle > 0).then_some((working, idle, unknown))
}

fn seat_state_summary(
    working: usize,
    idle: usize,
    unknown: usize,
    theme: &Theme,
) -> impl IntoElement {
    h_flex()
        .gap(px(spacing::XXXS))
        .items_center()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(
            h_flex()
                .gap(px(spacing::ICON_GAP))
                .items_center()
                .child(status_dot(
                    if working == 0 {
                        AppSeatStatus::Idle
                    } else {
                        AppSeatStatus::Running
                    },
                    theme,
                ))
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
        .when(unknown > 0, |summary| {
            summary
                .child("·")
                .child(format!("{unknown} status unknown"))
        })
}

fn should_show_needs_you_empty_state(visible_row_count: usize, has_more: bool) -> bool {
    visible_row_count == 0 && has_more
}

fn should_show_needs_you_page_rows(visible_row_count: usize, sidebar_rows_visible: bool) -> bool {
    visible_row_count > 0 && !sidebar_rows_visible
}

fn needs_you_heading(visible_count: usize, total_count: usize, expanded: bool) -> String {
    if !expanded && visible_count < total_count {
        format!("Needs you · {visible_count} of {total_count}")
    } else {
        format!("Needs you · {total_count}")
    }
}

fn needs_you_heading_for_page(
    visible_count: usize,
    exact_total: Option<usize>,
    expanded: bool,
) -> String {
    exact_total.map_or_else(
        || format!("Needs you · {visible_count} shown"),
        |total| needs_you_heading(visible_count, total, expanded),
    )
}

fn needs_you_toggle_label(
    exact_total: Option<usize>,
    loaded_count: usize,
    expanded: bool,
) -> Option<String> {
    let count = exact_total.unwrap_or(loaded_count);
    (count > NEEDS_YOU_PREVIEW_COUNT).then(|| {
        if expanded {
            "Show fewer".to_owned()
        } else if let Some(total) = exact_total {
            format!("Show all {total}")
        } else {
            "Show all loaded".to_owned()
        }
    })
}

#[allow(
    clippy::too_many_lines,
    reason = "Composes independent project sections into one ordered view."
)]
fn project_home_sections(
    model: &ProjectHomeModel,
    sidebar_has_needs_you_rows: bool,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
    #[cfg(feature = "offscreen-capture")]
    if let Some(state) = project_home_capture_state() {
        let mut sections = div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(PROJECT_HOME_SECTION_GAP));
        match state {
            ProjectHomeCaptureState::Loading => {
                sections = sections
                    .child(project_home_loading_section("Active work", theme, 3))
                    .child(project_home_needs_you_loading_section(theme));
            }
            ProjectHomeCaptureState::Error => {
                sections = sections.child(project_home_error_section(
                    "Active work",
                    "Couldn't load this project",
                    theme,
                    shell,
                ));
            }
        }
        return sections;
    }

    let mut sections = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP));
    if let Some(recovery) = super::project_lead_recovery::project_lead_recovery(model, theme, shell)
    {
        sections = sections.child(recovery);
    }
    sections = sections
        .child(super::project_active_work_rendering::project_home_active_work(model, theme, shell));
    let needs_you = match &model.needs_you {
        ProjectHomeSection::Ready(needs_you) => Some(needs_you),
        _ => None,
    };
    let project = model.project;
    if let Some(needs_you) = needs_you {
        let all_visible_rows = model.visible_needs_you_rows().unwrap_or_default();
        let visible_rows: Vec<_> = all_visible_rows
            .iter()
            .take(if model.needs_you_expanded {
                usize::MAX
            } else {
                NEEDS_YOU_PREVIEW_COUNT
            })
            .copied()
            .collect();
        let has_more = needs_you.next.is_some();
        if should_show_needs_you_empty_state(all_visible_rows.len(), has_more) {
            let weak = shell.clone();
            let empty = div()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child("No visible decisions on this page")
                .child(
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
            sections = sections.child(project_home_section(
                "Needs you",
                project_home_raised_group(empty, theme),
                theme,
            ));
        } else if should_show_needs_you_page_rows(
            visible_rows.len(),
            model.sidebar_needs_you_expanded && sidebar_has_needs_you_rows,
        ) {
            let mut rows = div().flex().flex_col().w_full();
            for (index, row) in visible_rows.iter().enumerate() {
                rows = rows.child(project_home_needs_you_row(
                    row, index, model, theme, shell, window, cx,
                ));
            }
            let exact_count = model.exact_visible_needs_you_count();
            let heading = needs_you_heading_for_page(
                visible_rows.len(),
                exact_count,
                model.needs_you_expanded,
            );
            let toggle_label = needs_you_toggle_label(
                exact_count,
                all_visible_rows.len(),
                model.needs_you_expanded,
            );
            let has_heading_actions = toggle_label.is_some() || needs_you.next.is_some();
            let mut heading_actions = h_flex().items_center().gap(px(spacing::XS));
            if let Some(label) = toggle_label {
                let weak = shell.clone();
                heading_actions = heading_actions.child(
                    Button::new("project-home-toggle-needs-you")
                        .label(label)
                        .small()
                        .ghost()
                        .text_color(theme.accent)
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                if let Some(home) = shell.project_home.as_mut() {
                                    home.toggle_needs_you_expanded();
                                }
                                cx.notify();
                            });
                        }),
                );
            }
            if needs_you.next.is_some() {
                let weak = shell.clone();
                heading_actions = heading_actions.child(
                    Button::new("project-home-more-decisions")
                        .label("See all in Inbox")
                        .small()
                        .ghost()
                        .on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                shell.enter_project_inbox(project, window, cx);
                                cx.notify();
                            });
                        }),
                );
            }
            let trailing = has_heading_actions.then(|| heading_actions.into_any_element());
            let section = div()
                .flex()
                .flex_col()
                .w_full()
                .gap(px(spacing::XS))
                .child(section_heading(heading, trailing, theme))
                .child(project_home_raised_group(rows, theme));
            sections = sections.child(section);
        }
    }
    match &model.needs_you {
        ProjectHomeSection::Ready(_) => {}
        ProjectHomeSection::Loading => {
            sections = sections.child(project_home_needs_you_loading_section(theme));
        }
        ProjectHomeSection::Failed(_) => {
            sections = sections.child(project_home_error_section(
                "Needs you",
                "Couldn't load this project",
                theme,
                shell,
            ));
        }
    }

    sections
}

fn project_home_needs_you_row(
    row: &crate::project_home::NeedsYouRow,
    index: usize,
    model: &ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
    let title = row.decision.request.question.clone();
    let requester = row.requester_name.as_deref().unwrap_or("A seat").to_owned();
    let waiting = waiting_time_label(row.waiting_seconds);
    let decision_id = row.decision.request.id;
    let project = row.decision.request.scope.project();
    let group_id = format!("project-home-needs-row-{decision_id}");
    let weak = shell.clone();
    let weak_snooze = shell.clone();
    let focus_handle = window
        .use_keyed_state(
            ProjectHomeRow::NeedsYou(decision_id).focus_key(),
            cx,
            |_, cx| cx.focus_handle(),
        )
        .read(cx)
        .clone();

    h_flex()
        .group(group_id.clone())
        .track_focus(&focus_handle)
        .tab_stop(false)
        .w_full()
        .text_size(px(META_SIZE))
        .h(px(PROJECT_HOME_DECISION_ROW_HEIGHT))
        .items_center()
        .gap(px(spacing::XS))
        .px(px(spacing::MD))
        .when(
            model.selected_row == Some(ProjectHomeRow::NeedsYou(decision_id)),
            |row| row.bg(theme.selected),
        )
        .when(index > 0, |this| {
            this.border_t_1().border_color(theme.border)
        })
        .when(focus_handle.contains_focused(window, cx), |mut this| {
            let style = std::mem::take(this.style());
            *this.style() = crate::theme::inset_focus_ring(theme)(style);
            this
        })
        .child(
            Button::new(format!("project-home-needs-you-{decision_id}"))
                .focus_ring(false)
                .text()
                .h_full()
                .flex_1()
                .min_w_0()
                .px(px(0.))
                .justify_start()
                .accessibility_label(format!("Open decision: {title}"))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap(px(spacing::SM))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(spacing::XXXS))
                                .child(div().truncate().text_size(px(BODY_SIZE)).child(title))
                                .child(
                                    h_flex()
                                        .gap(px(spacing::XS))
                                        .text_color(theme.text_muted)
                                        .child(requester)
                                        .child("·")
                                        .child(waiting),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.accent)
                                .child("Answer"),
                        ),
                )
                .on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_inbox_decision(project, decision_id, window, cx);
                    });
                }),
        )
        .child(project_home_needs_you_snooze_button(
            decision_id,
            group_id,
            weak_snooze,
        ))
}

fn project_home_needs_you_snooze_button(
    decision_id: hull_core::DecisionId,
    group_id: String,
    shell: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    Button::new(format!("project-home-snooze-{decision_id}"))
        .label("Snooze")
        .ghost()
        .h(px(CONTROL_HEIGHT_SM))
        .opacity(0.)
        .group_hover(group_id, |style| style.opacity(1.))
        .focus(|style| style.opacity(1.))
        .on_click(move |_, _, cx| {
            let _ = shell.update(cx, |shell, cx| {
                shell.session_snoozed_decisions.insert(decision_id);
                shell.session_snooze_undo = Some(decision_id);
                if let Some(home) = shell.project_home.as_mut() {
                    home.snoozed.clone_from(&shell.session_snoozed_decisions);
                }
                shell.refresh_inbox_count(cx);
                if let Some(inbox) = shell.inbox.clone() {
                    inbox.update(cx, |inbox, cx| {
                        inbox.snooze_from_project_home(decision_id, cx);
                    });
                }
                cx.notify();
            });
        })
}

#[cfg(feature = "offscreen-capture")]
#[derive(Clone, Copy)]
enum ProjectHomeCaptureState {
    Loading,
    Error,
}

#[cfg(feature = "offscreen-capture")]
fn project_home_capture_state() -> Option<ProjectHomeCaptureState> {
    // Keep state injection limited to an offscreen scenario. The seeded project and header still
    // come from Runtime; only the section state is simulated for visual capture.
    std::env::var_os("HULL_OFFSCREEN_SCENARIO")?;
    match std::env::var("HULL_CAPTURE_PROJECT_HOME_STATE")
        .ok()?
        .as_str()
    {
        "loading" => Some(ProjectHomeCaptureState::Loading),
        "error" => Some(ProjectHomeCaptureState::Error),
        _ => None,
    }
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
        .child(section_heading(title.into(), None, theme))
        .child(content)
}

pub(super) fn project_home_raised_group(
    content: impl IntoElement,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .border_1()
        .border_color(theme.border)
        .rounded(px(SURFACE_RADIUS))
        .bg(theme.raised)
        .overflow_hidden()
        .child(content)
}

pub(super) fn project_home_loading_section(
    title: &'static str,
    theme: &Theme,
    row_count: usize,
) -> impl IntoElement {
    super::widgets::loading_section_placeholder(title, theme, row_count, None)
}

fn project_home_needs_you_loading_section(theme: &Theme) -> impl IntoElement {
    super::widgets::loading_section_placeholder(
        "Needs you",
        theme,
        NEEDS_YOU_PREVIEW_COUNT,
        Some(PROJECT_HOME_DECISION_ROW_HEIGHT),
    )
}

pub(super) fn project_home_error_section(
    title: &'static str,
    message: &'static str,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let weak = shell.clone();
    project_home_section(
        title,
        project_home_raised_group(
            h_flex()
                .items_center()
                .gap(px(spacing::SM))
                .px(px(spacing::MD))
                .py(px(spacing::SM))
                .child(div().text_color(theme.status_error).child(message))
                .child(
                    Button::new(format!("retry-project-home-{title}"))
                        .label("Retry")
                        .small()
                        .ghost()
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, AppShell::request_project_home_load);
                        }),
                ),
            theme,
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
    let no_active_work = matches!(
        &model.active_work,
        ProjectHomeSection::Ready(snapshot) if snapshot.items.is_empty() && !snapshot.has_more
    );
    project_cost_label_for(&model.cost, no_active_work)
}

fn project_cost_label_for(cost: &ProjectCostSummary, no_active_work: bool) -> String {
    if cost.coverage == ProjectCostCoverage::Unknown {
        return "Cost unknown".to_owned();
    }
    let totals = cost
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
        return if cost.coverage == ProjectCostCoverage::Partial {
            "Cost unknown".to_owned()
        } else if no_active_work {
            "No cost yet".to_owned()
        } else {
            "Cost $0.00".to_owned()
        };
    }
    let prefix = if cost.coverage == ProjectCostCoverage::Partial {
        "At least "
    } else {
        ""
    };
    format!("{prefix}{}", totals.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::{
        AppSeatStatus, ProjectCostCoverage, ProjectCostSummary, needs_you_heading,
        needs_you_heading_for_page, needs_you_toggle_label, project_cost_label_for,
        seat_state_counts, should_show_needs_you_empty_state, should_show_needs_you_page_rows,
    };

    #[test]
    fn unpriced_project_usage_is_not_shown_as_zero_cost() {
        let cost = ProjectCostSummary {
            coverage: ProjectCostCoverage::Partial,
            amounts: Vec::new(),
        };

        assert_eq!(project_cost_label_for(&cost, true), "Cost unknown");
    }

    #[test]
    fn complete_project_cost_without_amounts_is_zero() {
        let cost = ProjectCostSummary {
            coverage: ProjectCostCoverage::Complete,
            amounts: Vec::new(),
        };

        assert_eq!(project_cost_label_for(&cost, false), "Cost $0.00");
        assert_eq!(project_cost_label_for(&cost, true), "No cost yet");
    }

    #[test]
    fn needs_you_empty_state_requires_an_additional_page() {
        assert!(!should_show_needs_you_empty_state(0, false));
        assert!(should_show_needs_you_empty_state(0, true));
        assert!(!should_show_needs_you_empty_state(1, true));
    }

    #[test]
    fn project_home_questions_remain_visible_when_sidebar_rows_are_absent() {
        assert!(should_show_needs_you_page_rows(1, false));
        assert!(!should_show_needs_you_page_rows(1, true));
        assert!(!should_show_needs_you_page_rows(0, false));
    }

    #[test]
    fn needs_you_heading_shows_visible_preview_and_exact_total() {
        assert_eq!(needs_you_heading(5, 12, false), "Needs you · 5 of 12");
        assert_eq!(needs_you_heading(12, 12, true), "Needs you · 12");
    }

    #[test]
    fn paginated_needs_you_expands_loaded_rows_without_inventing_a_total() {
        assert_eq!(
            needs_you_heading_for_page(5, None, false),
            "Needs you · 5 shown"
        );
        assert_eq!(
            needs_you_toggle_label(None, 9, false).as_deref(),
            Some("Show all loaded")
        );
        assert_eq!(
            needs_you_heading_for_page(9, None, true),
            "Needs you · 9 shown"
        );
        assert_eq!(
            needs_you_toggle_label(None, 9, true).as_deref(),
            Some("Show fewer")
        );
        assert_eq!(needs_you_toggle_label(None, 5, false), None);
    }

    #[test]
    fn fully_loaded_needs_you_keeps_exact_count_controls() {
        assert_eq!(
            needs_you_heading_for_page(5, Some(12), false),
            "Needs you · 5 of 12"
        );
        assert_eq!(
            needs_you_toggle_label(Some(12), 12, false).as_deref(),
            Some("Show all 12")
        );
        assert_eq!(needs_you_toggle_label(Some(5), 5, false), None);
    }

    #[test]
    fn project_seat_summary_counts_unconfirmed_remainder_without_calling_it_idle() {
        assert_eq!(
            seat_state_counts([
                AppSeatStatus::Running,
                AppSeatStatus::Idle,
                AppSeatStatus::Unknown,
                AppSeatStatus::Waiting,
            ]),
            Some((1, 1, 2))
        );
        assert_eq!(seat_state_counts([]), Some((0, 0, 0)));
        assert_eq!(seat_state_counts([AppSeatStatus::Unknown]), None);
    }
}
