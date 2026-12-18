use super::widgets::{PROJECT_HOME_MAX_WIDTH, PROJECT_HOME_SECTION_GAP};
use super::*;
use crate::components::{
    ActionSize, ActionVariant, action_button, error_state_with_button, page_title, section_heading,
};
use crate::hull_row::HullRow;
use crate::theme::ActiveHullTheme as _;
use gpui_kit::TestSupportExt as _;

pub(super) struct ProjectHomeViewInput<'a> {
    pub(super) model: Option<&'a ProjectHomeModel>,
    pub(super) fallback_project_name: Option<&'a str>,
    pub(super) project_id: Option<ProjectId>,
    pub(super) scroll: &'a gpui::ScrollHandle,
    pub(super) view: gpui::WeakEntity<super::project_home_view::ProjectHomeView>,
    pub(super) row_focus: &'a std::collections::HashMap<ProjectHomeRow, gpui::FocusHandle>,
    pub(super) completed_results:
        Option<&'a gpui::Entity<super::completed_results::CompletedResults>>,
    pub(super) lead_read_failure: Option<&'a std::rc::Rc<super::project_events::LeadReadFailure>>,
    pub(super) lead_read_busy: bool,
    pub(super) stop_team: super::stop_team::StopTeamState,
}

/// The quiet arrow button that returns from a mission or slice view to its parent.
pub(super) fn scope_back_button(
    id: impl Into<gpui::ElementId>,
    label: String,
) -> gpui_component::button::Button {
    action_button(id, ActionVariant::Quiet, ActionSize::Small)
        .icon(IconName::ArrowLeft)
        .label(label.clone())
        .accessibility_label(label)
}

pub(super) fn project_home_view(
    input: &ProjectHomeViewInput<'_>,
    shell: &gpui::WeakEntity<AppShell>,
    project_home_title_focus: &gpui::FocusHandle,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let ProjectHomeViewInput { model, .. } = *input;
    let mut content = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP))
        .child(project_home_header(
            input,
            shell,
            project_home_title_focus,
            cx,
        ));
    if let Some(model) = model {
        content = content
            .when(input.lead_read_failure.is_some_and(|failure| failure.selection == model.selection), |content| {
                content.child(
                    div()
                        .id("project-home-lead-read-error")
                        .role(gpui::Role::Status)
                        .aria_label("Couldn’t load the project lead.")
                        .text_color(theme.status_error)
                        .child("Couldn’t load the project lead.")
                        .test_support(),
                )
            })
            .when(model.team_file_rejected, |content| {
                content.child(
                    div()
                        .id("project-home-team-file-warning")
                        .role(gpui::Role::Status)
                        .aria_label(".hull/team.toml is invalid. Hull is using the saved team. Fix the file to update it.")
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(".hull/team.toml is invalid. Hull is using the saved team. Fix the file to update it."),
                )
            })
            .when(!model.mcp_failures.is_empty(), |content| {
                content.child(div().flex().flex_col().gap(px(spacing::XXS)).children(
                    model.mcp_failures.iter().enumerate().map(|(index, failure)| {
                        let message = format!("MCP server {}: {}", failure.server, failure.reason);
                        div()
                            .id(("project-home-mcp-warning", index))
                            .role(gpui::Role::Status)
                            .aria_label(message.clone())
                            .text_size(px(META_SIZE))
                            .text_color(theme.status_waiting)
                            .child(message)
                    }),
                ))
            })
            .when(matches!(model.mission_tree, ProjectHomeSection::Failed(_)), |content| {
                content.child(mission_tree_error(model, AppDestination::ProjectHome, shell, cx))
            })
            .child(project_home_sections(
                model,
                shell,
                input,
                window,
                cx,
            ));
    } else {
        content = content.child(super::widgets::loading_active_work(cx));
    }
    div()
        .id("project-home-scroll")
        .flex_1()
        .h_full()
        .overflow_y_scroll()
        .track_scroll(input.scroll)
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

/// Summarize the same work and deliveries the user can open on this page.
pub(super) fn scope_summary(
    model: &ProjectHomeModel,
    scope: hull_core::Scope,
    results: Option<&gpui::Entity<super::completed_results::CompletedResults>>,
    cx: &gpui::App,
) -> Option<String> {
    if let ProjectHomeSection::Ready(work) = &model.active_work
        && let Some(item) = work
            .items
            .iter()
            .find(|item| item.scope.is_some_and(|s| scope.contains(s)))
    {
        return Some(item.title.clone());
    }
    let results = results?.read(cx);
    let super::completed_results::CompletedResultsPage::Ready(page) = &results.items else {
        return None;
    };
    page.summaries
        .iter()
        .find(|(summary_scope, _)| scope.contains(*summary_scope))
        .map(|(_, title)| format!("Delivered · {title}"))
}

pub(super) fn project_scope_view(
    model: Option<&ProjectHomeModel>,
    scope: hull_core::Scope,
    scroll: &gpui::ScrollHandle,
    completed_results: Option<gpui::Entity<super::completed_results::CompletedResults>>,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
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
                    Some((
                        slice.name.as_str(),
                        slice.needs_you_count,
                        mission.goal.as_deref(),
                    ))
                } else {
                    Some((
                        mission.name.as_str(),
                        mission.needs_you_count,
                        mission.goal.as_deref(),
                    ))
                }
            }
            _ => None,
        });
    let (unresolved_message, loading) = match model {
        None => ("Loading mission details…", true),
        Some(model) => match &model.mission_tree {
            ProjectHomeSection::Loading => ("Loading mission details…", true),
            ProjectHomeSection::Failed(_) => ("Mission details unavailable", false),
            ProjectHomeSection::Ready(_) => {
                ("This mission or slice is no longer available.", false)
            }
        },
    };
    let project_name = model
        .filter(|model| model.project == scope.project())
        .map_or("project", ProjectHomeModel::project_name);
    let parent_scope = scope
        .slice()
        .and_then(|_| hull_core::Scope::new(scope.project(), scope.mission(), None).ok());
    let back_label = parent_scope.map_or_else(
        || format!("Back to {project_name}"),
        |_| "Back to mission".to_owned(),
    );
    let weak = shell.clone();
    // The back arrow shares the title's left edge; the quiet button's own padding sits outside it.
    let back = h_flex().child(
        scope_back_button(format!("project-scope-back-{scope:?}"), back_label)
            .ml(px(-spacing::SM))
            .on_click(move |_, window, cx| {
                // The view or window may already be closed.
                weak.update(cx, |shell, cx| {
                    if shell.destination == AppDestination::ProjectScope(scope) {
                        if let Some(parent_scope) = parent_scope {
                            shell.return_to_scope(parent_scope, window, cx);
                            if shell.destination == AppDestination::ProjectScope(parent_scope)
                                && let Some(focus) =
                                    shell.project_home_view.read(cx).slice_focus.clone()
                            {
                                focus.focus(window, cx);
                            }
                        } else {
                            shell.show_project_home(cx);
                            let home = shell.project_home_view.read(cx);
                            scope
                                .mission()
                                .and_then(|id| home.row_focus().get(&ProjectHomeRow::Mission(id)))
                                .unwrap_or(&home.title_focus)
                                .clone()
                                .focus(window, cx);
                        }
                    }
                })
                .ok();
            }),
    );
    let mut content = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP));
    content = if let Some((name, needs_you_count, goal)) = resolved {
        let scoped_items = model.and_then(|model| match &model.active_work {
            ProjectHomeSection::Ready(snapshot) => Some(
                snapshot
                    .items
                    .iter()
                    .filter(|item| {
                        item.scope
                            .as_ref()
                            .is_some_and(|item_scope| scope.contains(*item_scope))
                    })
                    .collect::<Vec<_>>(),
            ),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
        });
        let idle = needs_you_count == 0 && scoped_items.as_ref().is_some_and(Vec::is_empty);
        let weak = shell.clone();
        let heading = div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(spacing::XS))
            .child(page_title(name.to_owned()))
            .when_some(
                goal.filter(|goal| !goal.trim().is_empty()),
                |heading, goal| {
                    heading.child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(goal.to_owned()),
                    )
                },
            )
            .when(needs_you_count > 0, |heading| {
                let label = format!("{needs_you_count} waiting on you");
                heading.child(
                    HullRow::new(format!("project-scope-inbox-{scope:?}"))
                        .focusable()
                        .accessibility_label(format!("{label}, open in Inbox"))
                        .hover_background(theme.hover)
                        .w_full()
                        .h(px(crate::theme::CONTROL_HEIGHT))
                        .items_center()
                        .justify_between()
                        .px(px(spacing::MD))
                        .text_size(px(BODY_SIZE))
                        .child(div().text_color(theme.accent).child(label))
                        .child(
                            h_flex()
                                .gap(px(spacing::XXS))
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child("Open in Inbox")
                                .child(
                                    Icon::new(IconName::ChevronRight)
                                        .size(px(crate::theme::INLINE_ICON_SIZE)),
                                ),
                        )
                        .on_click(move |_, window, cx| {
                            weak.update(cx, |shell, cx| {
                                if shell.destination == AppDestination::ProjectScope(scope) {
                                    shell.enter_scope_inbox(scope, window, cx);
                                }
                            })
                            .ok();
                        }),
                )
            });
        let mut content = content.child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap(px(spacing::LG))
                .child(back)
                .child(heading),
        );
        let slices = if scope.slice().is_none() {
            super::project_scope_slices::project_scope_slices(
                model,
                scope,
                completed_results.as_ref(),
                shell,
                window,
                cx,
            )
        } else {
            None
        };
        let has_slices = slices.is_some();
        content = content.children(slices);
        if let Some(model) = model {
            match &model.active_work {
                ProjectHomeSection::Ready(_) => {
                    let items = scoped_items.unwrap_or_default();
                    if !items.is_empty() {
                        let rows =
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .children(items.iter().enumerate().map(|(index, item)| {
                                super::project_active_work_rendering::project_home_active_work_row(
                                    index, item, model, shell, cx,
                                )
                            }));
                        content = content.child(project_home_section(
                            "Active work",
                            project_home_raised_group(rows, cx),
                            cx,
                        ));
                    } else if !has_slices {
                        content = content.child(crate::components::empty_state_note(
                            "Nothing running here yet.",
                            cx,
                        ));
                    }
                }
                ProjectHomeSection::Loading => {
                    content = content.child(super::widgets::loading_active_work(cx))
                }
                ProjectHomeSection::Failed(_) => {
                    content = content.child(project_home_active_work_error(
                        model.selection,
                        model.active_work_read,
                        AppDestination::ProjectScope(scope),
                        shell,
                        cx,
                    ))
                }
            }
        }
        if let Some(results) = completed_results {
            content = content.child(results);
        }
        if scope.slice().is_none() {
            content = content.child(mission_usage_line(model, scope, idle, cx));
        }
        content
    } else {
        let content = content.child(back);
        let content = if loading {
            content.child(
                crate::components::loading_status(
                    "mission-details-loading",
                    unresolved_message,
                    cx,
                )
                .test_support(),
            )
        } else if let Some(model) =
            model.filter(|model| matches!(model.mission_tree, ProjectHomeSection::Failed(_)))
        {
            content.child(mission_tree_error(
                model,
                AppDestination::ProjectScope(scope),
                shell,
                cx,
            ))
        } else {
            content.child(
                div()
                    .id("mission-details-unavailable")
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child(unresolved_message),
            )
        };
        if scope.slice().is_none() {
            content.child(mission_usage_line(model, scope, false, cx))
        } else {
            content
        }
    };
    div()
        .id("project-scope-scroll")
        .track_scroll(scroll)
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

fn mission_tree_error(
    model: &ProjectHomeModel,
    destination: AppDestination,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let weak = shell.clone();
    let selection = model.selection;
    let read = model.mission_tree_read;
    let root_blocked = !matches!(
        model.root_recovery_issue,
        None | Some(crate::runtime_data::ProjectRecoveryIssue::ContextUnavailable)
    );
    error_state_with_button(
        "retry-project-mission-tree".into(),
        "Mission details unavailable.",
        action_button(
            "retry-project-mission-tree",
            ActionVariant::Quiet,
            ActionSize::Small,
        )
        .label("Retry")
        .disabled(root_blocked)
        .on_click(move |_, _, cx| {
            weak.update(cx, |shell, cx| {
                shell.retry_project_mission_tree(selection, read, destination, cx)
            })
            .ok();
        }),
        cx,
    )
}

/// The muted usage line that ends a mission page; an idle mission prefixes it with "Idle · ".
fn mission_usage_line(
    model: Option<&ProjectHomeModel>,
    scope: hull_core::Scope,
    idle: bool,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let usage = model
        .filter(|model| {
            model.project == scope.project() && model.mission_usage_mission == scope.mission()
        })
        .map(|model| &model.mission_usage);
    let (usage_content, show_retry) = match usage {
        Some(ProjectHomeSection::Ready(usage)) => {
            let line = crate::format::usage_label(usage).map_or_else(
                || "No usage yet".to_owned(),
                |cost| {
                    format!(
                        "{cost} · {} tokens",
                        crate::format::grouped_count(usage_tokens(usage))
                    )
                },
            );
            let line = if idle {
                format!("Idle · {line}")
            } else {
                line
            };
            (line.into_any_element(), false)
        }
        Some(ProjectHomeSection::Failed(_)) => ("Usage unavailable".into_any_element(), true),
        Some(ProjectHomeSection::Loading) | None => ("Loading usage…".into_any_element(), false),
    };
    let tooltip_usage = h_flex()
        .id("mission-usage-summary")
        .when(
            matches!(usage, Some(ProjectHomeSection::Loading) | None),
            |row| row.role(gpui::Role::Status).aria_label("Loading usage…"),
        )
        .when(show_retry, |row| {
            row.role(gpui::Role::Status).aria_label("Usage unavailable")
        })
        .items_center()
        .min_h(px(CONTROL_HEIGHT_SM))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .tooltip(|window, cx| {
            Tooltip::new("Includes this mission and its slices.").build(window, cx)
        })
        .child(usage_content);
    tooltip_usage.into_any_element()
}

fn usage_tokens(usage: &hull_core::UsageTotals) -> u64 {
    usage
        .input_tokens
        .saturating_add(usage.output_tokens)
        .saturating_add(usage.cache_read_tokens)
        .saturating_add(usage.cache_write_tokens)
}

fn project_home_header(
    input: &ProjectHomeViewInput<'_>,
    shell: &gpui::WeakEntity<AppShell>,
    project_home_title_focus: &gpui::FocusHandle,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let ProjectHomeViewInput {
        project_id,
        model,
        fallback_project_name,
        stop_team,
        ..
    } = *input;
    let stop_team_button = stop_team_button(stop_team, shell, cx);
    let project_name = model
        .map(ProjectHomeModel::project_name)
        .or(fallback_project_name)
        .unwrap_or("Project");
    let new_work_shortcut = cx
        .try_global::<crate::keymap::KeymapState>()
        .and_then(|keymap| keymap.chord(crate::keymap::ActionId::NewWork))
        .map(str::to_owned);
    let theme = cx.hull_theme();
    let lead_failure = input
        .lead_read_failure
        .filter(|failure| model.is_some_and(|model| model.selection == failure.selection))
        .cloned();
    let lead_read_busy = input.lead_read_busy;
    let root_recovery = model.and_then(|model| {
        super::project_root_recovery::project_root_recovery_notice(model, shell, cx)
    });
    let metadata = super::project_home_metadata::project_home_metadata(
        model,
        root_recovery.is_some(),
        shell,
        cx,
    );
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
                        .id(project_id.map_or_else(
                            || "project-home-title".to_owned(),
                            |project| format!("project-home-title-{project}"),
                        ))
                        .debug_selector(|| "project-home-title".into())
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
                                    let current_project = shell
                                        .runtime_data
                                        .as_ref()
                                        .map(crate::runtime_data::RuntimeProjectData::project)
                                        .or_else(|| {
                                            shell.project_home.as_ref().map(|home| home.project)
                                        });
                                    if shell.destination == AppDestination::ProjectHome
                                        && current_project == Some(project)
                                    {
                                        shell.rename_project(project, window, cx);
                                    }
                                })
                                .ok();
                            }
                        }),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(spacing::XS))
                        .children(stop_team_button)
                        .child(
                            crate::components::action_button(
                                project_id.map_or_else(
                                    || "project-home-message-lead".to_owned(),
                                    |project| format!("project-home-message-lead-{project}"),
                                ),
                                crate::components::ActionVariant::Primary,
                                crate::components::ActionSize::Default,
                            )
                            .label(if lead_failure.is_some() {
                                "Retry"
                            } else {
                                "Message lead"
                            })
                            .accessibility_label(if lead_failure.is_some() {
                                "Retry loading project lead"
                            } else {
                                "Message lead"
                            })
                            .disabled(lead_failure.is_some() && lead_read_busy)
                            .when_some(
                                lead_failure
                                    .is_none()
                                    .then_some(new_work_shortcut)
                                    .flatten()
                                    .and_then(|shortcut| {
                                        crate::keymap::parse_chord(&shortcut).ok()
                                    }),
                                |button, shortcut| button.child(Kbd::new(shortcut)),
                            )
                            .on_click(move |_, window, cx| {
                                // The view or window may already be closed.
                                weak.update(cx, |shell, cx| {
                                    let current_project = shell
                                        .runtime_data
                                        .as_ref()
                                        .map(crate::runtime_data::RuntimeProjectData::project);
                                    if shell.destination == AppDestination::ProjectHome
                                        && current_project == project_id
                                    {
                                        if let Some(failure) = &lead_failure {
                                            shell.retry_project_lead_read(
                                                failure.clone(),
                                                window,
                                                cx,
                                            );
                                        } else if shell
                                            .lead_read_failure
                                            .as_ref()
                                            .is_none_or(|failure| !failure.is_current(shell))
                                        {
                                            shell.open_lead_chat(window, cx);
                                        }
                                    }
                                })
                                .ok();
                            }),
                        ),
                ),
        )
        .when(
            model.is_some_and(|model| model.archived == Some(true)),
            |header| {
                header.child(
                    div()
                        .id("project-home-archive-status")
                        .role(gpui::Role::Status)
                        .aria_label("Archived")
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Archived")
                        .test_support(),
                )
            },
        )
        .when(
            !model.is_some_and(ProjectHomeModel::shows_unavailable_folder_recovery),
            |header| header.child(metadata),
        )
        .when_some(root_recovery, gpui::ParentElement::child)
}

/// Stop team sits left of Message lead only while a seat in the project is running.
fn stop_team_button(
    state: super::stop_team::StopTeamState,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> Option<gpui_component::button::Button> {
    use super::stop_team::StopTeamState;
    let (project, stopping) = match state {
        StopTeamState::Hidden => return None,
        StopTeamState::Ready(project) => (project, false),
        StopTeamState::Stopping(project) => (project, true),
    };
    let shortcut = cx
        .try_global::<crate::keymap::KeymapState>()
        .and_then(|keymap| keymap.chord(crate::keymap::ActionId::StopTeam))
        .and_then(|chord| crate::keymap::parse_chord(chord).ok());
    let tooltip = match &shortcut {
        Some(shortcut) => format!(
            "{} ({})",
            super::stop_team::STOP_TEAM_TOOLTIP,
            gpui_component::kbd::Kbd::format(shortcut)
        ),
        None => super::stop_team::STOP_TEAM_TOOLTIP.to_owned(),
    };
    let weak = shell.clone();
    Some(
        crate::components::action_button(
            format!("project-home-stop-team-{project}"),
            crate::components::ActionVariant::Default,
            crate::components::ActionSize::Default,
        )
        .label(if stopping { "Stopping…" } else { "Stop team" })
        .accessibility_label(if stopping {
            "Stopping team"
        } else {
            "Stop team"
        })
        .tooltip(tooltip)
        .disabled(stopping)
        .on_click(move |_, window, cx| {
            // The view or window may already be closed.
            weak.update(cx, |shell, cx| shell.stop_team(window, cx))
                .ok();
        }),
    )
}

pub(super) fn project_seat_state_counts(
    model: &ProjectHomeModel,
    seats: &[crate::project_home::ProjectHomeSeat],
) -> Option<Vec<(usize, &'static str)>> {
    if model.folder_issue.is_some() || model.recovery_issue.is_some() {
        return None;
    }
    use crate::project_home::ProjectSeatStatus;
    let mut counts = [
        (0, "working"),
        (0, "waiting"),
        (0, "failed"),
        (0, "interrupted"),
        (0, "idle"),
        (0, "status unknown"),
    ];
    for seat in seats {
        let slot = match model.seat_status(seat) {
            ProjectSeatStatus::Running => 0,
            ProjectSeatStatus::Queued | ProjectSeatStatus::Waiting => 1,
            ProjectSeatStatus::Failed => 2,
            ProjectSeatStatus::Interrupted => 3,
            ProjectSeatStatus::Idle => 4,
            ProjectSeatStatus::Unknown => 5,
        };
        counts[slot].0 += 1;
    }
    Some(counts.into_iter().filter(|(count, _)| *count > 0).collect())
}

pub(super) fn seat_state_summary(
    counts: &[(usize, &'static str)],
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let labels = counts
        .iter()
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
    input: &ProjectHomeViewInput<'_>,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
    let mut sections = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP));
    let missions = if model.shows_unavailable_folder_recovery() {
        None
    } else {
        sections = sections
            .children(
                super::project_active_work_rendering::project_home_needs_you(
                    model,
                    &input.view,
                    input.scroll,
                    input.row_focus,
                    window,
                    cx,
                ),
            )
            .children(
                super::project_active_work_rendering::project_home_active_work(model, shell, cx),
            );
        super::project_active_work_rendering::project_home_missions(
            model,
            input.completed_results,
            &input.view,
            input.scroll,
            input.row_focus,
            window,
            cx,
        )
    };
    sections
        .children(missions)
        .children(input.completed_results.cloned())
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
    crate::components::raised_surface(theme)
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(content)
}

pub(super) fn project_home_active_work_error(
    selection: ProjectSelection,
    active_work_read: ProjectSelection,
    destination: AppDestination,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> impl IntoElement {
    let weak = shell.clone();
    let retry_id = gpui::ElementId::from("retry-project-home-Active work");
    project_home_section(
        "Active work",
        project_home_raised_group(
            error_state_with_button(
                retry_id.clone(),
                "Couldn't load this project",
                action_button(retry_id, ActionVariant::Quiet, ActionSize::Small)
                    .debug_selector(|| "retry-project-home-Active work".to_owned())
                    .label("Retry")
                    .on_click(move |_, _, cx| {
                        // The view or window may already be closed.
                        weak.update(cx, |shell, cx| {
                            if shell.destination == destination
                                && shell.project_home.as_ref().is_some_and(|home| {
                                    home.selection == selection
                                        && home.active_work_read == active_work_read
                                        && matches!(home.active_work, ProjectHomeSection::Failed(_))
                                })
                                && shell
                                    .runtime_data
                                    .as_ref()
                                    .is_some_and(|data| data.project() == selection.project())
                            {
                                shell.request_project_home_load(cx);
                            }
                        })
                        .ok();
                    }),
                cx,
            )
            .px(px(spacing::MD))
            .py(px(spacing::SM)),
            cx,
        ),
        cx,
    )
}

pub(super) fn project_cost_label_for(
    cost: Option<ProjectCostSummary>,
    no_active_work: bool,
) -> String {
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
