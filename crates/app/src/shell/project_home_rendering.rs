use super::ProjectLoadError::{Runtime, TaskFailed};
use super::*;
use crate::components::{page_title, section_heading};
use crate::theme::ActiveHullTheme as _;
use gpui_component::FocusableExt;

pub(super) struct ProjectHomeViewInput<'a> {
    pub(super) model: Option<&'a ProjectHomeModel>,
    pub(super) fallback_project_name: Option<&'a str>,
    pub(super) project_id: Option<ProjectId>,
    pub(super) completed_work_focus: &'a gpui::FocusHandle,
}

pub(super) fn project_home_view(
    input: &ProjectHomeViewInput<'_>,
    shell: &gpui::WeakEntity<AppShell>,
    project_home_title_focus: &gpui::FocusHandle,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let ProjectHomeViewInput {
        model,
        fallback_project_name,
        project_id,
        completed_work_focus,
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
            shell,
            new_work_shortcut,
            project_home_title_focus,
            cx,
        ));
    if let Some(model) = model {
        content = content
            .when(!model.mcp_failures.is_empty(), |content| {
                content.child(div().flex().flex_col().gap(px(spacing::XXS)).children(
                    model.mcp_failures.iter().map(|failure| {
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.status_waiting)
                            .child(format!("MCP server {}: {}", failure.server, failure.reason))
                    }),
                ))
            })
            .child(project_home_sections(
                model,
                shell,
                completed_work_focus,
                window,
                cx,
            ));
    } else {
        content = content
            .child(super::widgets::loading_section_placeholder(
                "Active work",
                3,
                None,
                cx,
            ))
            .child(project_home_needs_you_loading_section(cx));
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
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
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
                    // The view or window may already be closed.
                    weak.update(cx, AppShell::show_project_home).ok();
                }),
        );
    content = if let Some((name, needs_you_count)) = resolved {
        let mut content = content.child(page_title(name.to_owned())).child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(format!("{needs_you_count} waiting on you")),
        );
        if scope.slice().is_none() {
            content = content.child(mission_usage_header(model, scope, shell, cx));
            if let Some(slices) =
                super::project_scope_slices::project_scope_slices(model, scope, shell, cx)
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
            content.child(mission_usage_header(model, scope, shell, cx))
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
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let usage = model
        .filter(|model| {
            model.project == scope.project() && model.mission_usage_mission == scope.mission()
        })
        .map(|model| &model.mission_usage);
    let (usage_content, show_retry) = match usage {
        Some(ProjectHomeSection::Ready(usage)) => (
            crate::project_home::mission_usage_line(usage).into_any_element(),
            false,
        ),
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
                        // The view or window may already be closed.
                        weak.update(cx, |shell, cx| {
                            shell.refresh_selected_mission_usage(cx);
                        })
                        .ok();
                    }),
            )
            .into_any_element()
    } else {
        tooltip_usage.into_any_element()
    }
}

fn project_home_metadata(
    model: Option<&ProjectHomeModel>,
    root_recovery_visible: bool,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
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
                properties = properties.child(match error {
                    ProjectLoadError::Busy => "Project data is busy",
                    ProjectLoadError::ExecutorStopped => "Project data service stopped",
                    Runtime(_) | TaskFailed(_) => "Couldn't load project data",
                });
            }
        }
        match &model.seats {
            ProjectHomeSection::Ready(seats) => {
                let seat_count = seats.len();
                let seat_suffix = if seat_count == 1 { "" } else { "s" };
                properties = properties.child(format!("{seat_count} seat{seat_suffix}"));
                if let Some((working, idle, unknown)) = project_seat_state_counts(model, seats) {
                    properties = properties.child(seat_state_summary(working, idle, unknown, cx));
                } else {
                    live_status_note = Some("Live status is unconfirmed.".to_owned());
                }
            }
            ProjectHomeSection::Loading => properties = properties.child("Loading seats"),
            ProjectHomeSection::Failed(_) => {
                properties = properties.child("Seat count unavailable");
            }
        }
        let no_active_work = matches!(
            &model.active_work,
            ProjectHomeSection::Ready(snapshot) if snapshot.items.is_empty() && !snapshot.has_more
        );
        properties = properties.child(
            h_flex()
                .gap(px(spacing::XXXS))
                .child(Icon::new(IconName::ChartPie).size(px(ICON_SIZE)))
                .child(project_cost_label_for(model.cost, no_active_work)),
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
    shell: &gpui::WeakEntity<AppShell>,
    new_work_shortcut: Option<String>,
    project_home_title_focus: &gpui::FocusHandle,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let root_recovery = model.and_then(|model| {
        super::project_root_recovery::project_root_recovery_notice(model, shell, cx)
    });
    let metadata = project_home_metadata(model, root_recovery.is_some(), cx);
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
                                // The view or window may already be closed.
                                weak.update(cx, |shell, cx| {
                                    shell.rename_project(project, window, cx);
                                })
                                .ok();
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
                                    // The view or window may already be closed.
                                    weak.update(cx, |shell, cx| shell.open_new_work(window, cx))
                                        .ok();
                                }),
                        ),
                ),
        )
        .child(metadata)
        .when_some(root_recovery, gpui::ParentElement::child)
}

fn project_seat_state_counts(
    model: &ProjectHomeModel,
    seats: &[crate::project_home::ProjectHomeSeat],
) -> Option<(usize, usize, usize)> {
    if model.folder_issue.is_some() || model.recovery_issue.is_some() {
        return None;
    }
    seat_state_counts(
        seats
            .iter()
            .map(|seat| crate::view_model::app_seat_status_for_view(&seat.view)),
    )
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
            | AppSeatStatus::Unknown => unknown += 1,
        }
    }
    (total == 0 || working + idle > 0).then_some((working, idle, unknown))
}

fn seat_state_summary(
    working: usize,
    idle: usize,
    unknown: usize,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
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
                    cx,
                ))
                .child(format!("{working} working")),
        )
        .child("·")
        .child(
            h_flex()
                .gap(px(spacing::ICON_GAP))
                .items_center()
                .child(status_dot(AppSeatStatus::Idle, cx))
                .child(format!("{idle} idle")),
        )
        .when(unknown > 0, |summary| {
            summary
                .child("·")
                .child(format!("{unknown} status unknown"))
        })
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

#[expect(
    clippy::too_many_lines,
    reason = "Composes independent project sections into one ordered view."
)]
fn project_home_sections(
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    completed_work_focus: &gpui::FocusHandle,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
    let theme = cx.hull_theme();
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
                    .child(project_home_loading_section("Active work", 3, cx))
                    .child(project_home_loading_section("Completed results", 3, cx))
                    .child(project_home_needs_you_loading_section(cx));
            }
            ProjectHomeCaptureState::Error => {
                sections = sections.child(project_home_error_section("Active work", shell, cx));
            }
        }
        return sections;
    }

    let mut sections = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP));
    if let Some(recovery) = super::project_lead_recovery::project_lead_recovery(model, shell, cx) {
        sections = sections.child(recovery);
    }
    sections = sections
        .child(super::project_active_work_rendering::project_home_active_work(model, shell, cx))
        .child(
            super::project_completed_work_rendering::project_home_completed_work(
                model,
                shell,
                completed_work_focus,
                window,
                cx,
            ),
        );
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
        if all_visible_rows.is_empty() && has_more {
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
                            // The view or window may already be closed.
                            weak.update(cx, |shell, cx| {
                                shell.enter_project_inbox(project, window, cx);
                                cx.notify();
                            })
                            .ok();
                        }),
                );
            sections = sections.child(project_home_section(
                "Needs you",
                project_home_raised_group(empty, cx),
                cx,
            ));
        } else if !visible_rows.is_empty() {
            let mut rows = div().flex().flex_col().w_full();
            for (index, row) in visible_rows.iter().enumerate() {
                let title = row.decision.request.question.clone();
                let requester = row.requester_name.as_deref().unwrap_or("A seat").to_owned();
                let waiting = format!(
                    "Waiting {}",
                    crate::format::relative_age(row.waiting_seconds)
                );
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
                rows = rows.child(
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
                            *this.style() = crate::theme::inset_focus_ring(cx)(style);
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
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(BODY_SIZE))
                                                        .child(title),
                                                )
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
                                    // The view or window may already be closed.
                                    weak.update(cx, |shell, cx| {
                                        shell.open_inbox_decision(project, decision_id, window, cx);
                                    })
                                    .ok();
                                }),
                        )
                        .child(
                            Button::new(format!("project-home-snooze-{decision_id}"))
                                .label("Snooze")
                                .ghost()
                                .h(px(CONTROL_HEIGHT_SM))
                                .opacity(0.)
                                .group_hover(group_id, |style| style.opacity(1.))
                                .focus(|style| style.opacity(1.))
                                .on_click(move |_, _, cx| {
                                    // The view or window may already be closed.
                                    weak_snooze
                                        .update(cx, |shell, cx| {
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
                                        })
                                        .ok();
                                }),
                        ),
                );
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
                            // The view or window may already be closed.
                            weak.update(cx, |shell, cx| {
                                if let Some(home) = shell.project_home.as_mut() {
                                    home.toggle_needs_you_expanded();
                                }
                                cx.notify();
                            })
                            .ok();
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
                            // The view or window may already be closed.
                            weak.update(cx, |shell, cx| {
                                shell.enter_project_inbox(project, window, cx);
                                cx.notify();
                            })
                            .ok();
                        }),
                );
            }
            let trailing = has_heading_actions.then(|| heading_actions.into_any_element());
            let section = div()
                .flex()
                .flex_col()
                .w_full()
                .gap(px(spacing::XS))
                .child(section_heading(heading, trailing, cx))
                .child(project_home_raised_group(rows, cx));
            sections = sections.child(section);
        }
    }
    match &model.needs_you {
        ProjectHomeSection::Ready(_) => {}
        ProjectHomeSection::Loading => {
            sections = sections.child(project_home_needs_you_loading_section(cx));
        }
        ProjectHomeSection::Failed(_) => {
            sections = sections.child(project_home_error_section("Needs you", shell, cx));
        }
    }

    sections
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
    cx: &gpui::App,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(spacing::XS))
        .child(section_heading(title.into(), None, cx))
        .child(content)
}

pub(super) fn project_home_raised_group(
    content: impl IntoElement,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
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
    row_count: usize,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    super::widgets::loading_section_placeholder(title, row_count, None, cx)
}

fn project_home_needs_you_loading_section(cx: &gpui::App) -> impl IntoElement + use<> {
    super::widgets::loading_section_placeholder(
        "Needs you",
        NEEDS_YOU_PREVIEW_COUNT,
        Some(PROJECT_HOME_DECISION_ROW_HEIGHT),
        cx,
    )
}

pub(super) fn project_home_error_section(
    title: &'static str,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let weak = shell.clone();
    project_home_section(
        title,
        project_home_raised_group(
            h_flex()
                .items_center()
                .gap(px(spacing::SM))
                .px(px(spacing::MD))
                .py(px(spacing::SM))
                .child(
                    div()
                        .text_color(theme.status_error)
                        .child("Couldn't load this project"),
                )
                .child(
                    Button::new(format!("retry-project-home-{title}"))
                        .label("Retry")
                        .small()
                        .ghost()
                        .on_click(move |_, _, cx| {
                            // The view or window may already be closed.
                            weak.update(cx, AppShell::request_project_home_load).ok();
                        }),
                ),
            cx,
        ),
        cx,
    )
}

fn project_cost_label_for(cost: Option<ProjectCostSummary>, no_active_work: bool) -> String {
    let Some(cost) = cost else {
        return "Cost unknown".to_owned();
    };
    crate::format::cost_label(cost.cost_microusd, cost.responses, cost.priced_responses)
        .unwrap_or_else(|| {
            if no_active_work {
                "No cost yet".to_owned()
            } else {
                "Cost $0.00".to_owned()
            }
        })
}
