use super::ProjectLoadError::{Runtime, TaskFailed};
use super::project_home_geometry::{PROJECT_HOME_MAX_WIDTH, PROJECT_HOME_SECTION_GAP};
use super::*;
use crate::components::{page_title, section_heading};
use crate::theme::ActiveHullTheme as _;

pub(super) struct ProjectHomeViewInput<'a> {
    pub(super) model: Option<&'a ProjectHomeModel>,
    pub(super) fallback_project_name: Option<&'a str>,
    pub(super) project_id: Option<ProjectId>,
    pub(super) completed_work_focus: &'a gpui::FocusHandle,
    pub(super) data_reset_notice: Option<&'a str>,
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
        data_reset_notice,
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
    if let Some(notice) = data_reset_notice {
        content = content.child(super::widgets::data_reset_strip(notice, shell, cx));
    }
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
        content = content.child(super::widgets::loading_section_placeholder(
            "Active work",
            3,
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
        let weak = shell.clone();
        let mut content = content.child(page_title(name.to_owned()));
        if needs_you_count > 0 {
            content = content.child(
                Button::new("project-scope-inbox")
                    .label(format!("{needs_you_count} waiting on you"))
                    .small()
                    .ghost()
                    .on_click(move |_, window, cx| {
                        weak.update(cx, |shell, cx| {
                            shell.enter_project_inbox(scope.project(), window, cx)
                        })
                        .ok();
                    }),
            );
        }
        if scope.slice().is_none() {
            content = content.child(mission_usage_header(model, scope, shell, cx));
            if let Some(slices) =
                super::project_scope_slices::project_scope_slices(model, scope, shell, cx)
            {
                content = content.child(slices);
            }
        }
        if let Some(model) = model {
            match &model.active_work {
                ProjectHomeSection::Ready(snapshot) => {
                    let items = snapshot
                        .items
                        .iter()
                        .filter(|item| {
                            item.scope.as_ref().is_some_and(|item_scope| {
                                item_scope.project() == scope.project()
                                    && item_scope.mission() == scope.mission()
                                    && (scope.slice().is_none()
                                        || item_scope.slice() == scope.slice())
                            })
                        })
                        .collect::<Vec<_>>();
                    let rows =
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .children(items.iter().enumerate().map(|(index, item)| {
                                super::project_active_work_rendering::project_home_active_work_row(
                                    index, item, model, cx,
                                )
                            }));
                    content = content.child(if items.is_empty() {
                        crate::components::empty_state_note("Nothing running here yet.", cx)
                            .into_any_element()
                    } else {
                        project_home_section("Active work", project_home_raised_group(rows, cx), cx)
                            .into_any_element()
                    });
                }
                ProjectHomeSection::Loading => {
                    content = content.child(project_home_loading_section("Active work", 3, cx))
                }
                ProjectHomeSection::Failed(_) => {
                    content = content.child(project_home_error_section("Active work", shell, cx))
                }
            }
        }
        content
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
                let mut seat_summary = h_flex()
                    .gap(px(spacing::XXS))
                    .child(format!("{seat_count} seat{seat_suffix}"));
                if let Some((working, waiting, idle, unknown)) =
                    project_seat_state_counts(model, seats)
                {
                    if working + waiting + idle + unknown > 0 {
                        seat_summary = seat_summary
                            .child("·")
                            .child(seat_state_summary(working, waiting, idle, unknown, cx));
                    }
                } else {
                    live_status_note = Some("Live status is unconfirmed.".to_owned());
                }
                properties = properties.child(seat_summary);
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
                    h_flex().items_center().gap(px(spacing::XS)).child(
                        Button::new("project-home-message-lead")
                            .label("Message lead")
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
                                weak.update(cx, |shell, cx| shell.open_lead_chat(window, cx))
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
) -> Option<(usize, usize, usize, usize)> {
    if model.folder_issue.is_some() || model.recovery_issue.is_some() {
        return None;
    }
    use crate::project_home::ProjectSeatStatus;
    let (mut working, mut waiting, mut idle, mut unknown) = (0, 0, 0, 0);
    for seat in seats {
        match model.seat_status(seat) {
            ProjectSeatStatus::Running => working += 1,
            ProjectSeatStatus::Queued | ProjectSeatStatus::Waiting => waiting += 1,
            ProjectSeatStatus::Idle => idle += 1,
            ProjectSeatStatus::Unknown => unknown += 1,
        }
    }
    Some((working, waiting, idle, unknown))
}

fn seat_state_summary(
    working: usize,
    waiting: usize,
    idle: usize,
    unknown: usize,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let labels = [
        (working, "working"),
        (waiting, "waiting"),
        (idle, "idle"),
        (unknown, "status unknown"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, label)| format!("{count} {label}"))
    .collect::<Vec<_>>()
    .join(" · ");
    div()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(labels)
}

fn project_home_sections(
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    completed_work_focus: &gpui::FocusHandle,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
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
    if let Some(count) = model
        .exact_visible_needs_you_count()
        .filter(|count| *count > 0)
    {
        let project = model.project;
        let weak = shell.clone();
        let focus = window
            .use_keyed_state(ProjectHomeRow::Inbox.focus_key(), cx, |_, cx| {
                cx.focus_handle()
            })
            .read(cx)
            .clone();
        let label = format!("{count} waiting in Inbox");
        sections = sections.child(
            Button::new("project-home-inbox")
                .debug_selector(|| "project-home-inbox".to_owned())
                .accessibility_label(label.clone())
                .track_focus(&focus)
                .ghost()
                .w_full()
                .mt(-px(spacing::SM))
                .px(px(spacing::MD))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(label)
                        .child(Icon::new(IconName::ChevronRight).size(px(ICON_SIZE))),
                )
                .on_click(move |_, window, cx| {
                    // The view or window may already be closed.
                    weak.update(cx, |shell, cx| {
                        shell.enter_project_inbox(project, window, cx)
                    })
                    .ok();
                }),
        );
    }

    sections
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
    super::widgets::loading_section_placeholder(title, row_count, cx)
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
                        .debug_selector(move || format!("retry-project-home-{title}"))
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
