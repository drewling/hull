use super::widgets::PROJECT_HOME_SECTION_GAP;
use super::*;
use crate::components::{
    ActionSize, ActionVariant, action_button, error_state_with_button, page_column, page_title,
    section_heading,
};
use crate::theme::ActiveHullTheme as _;
use gpui_kit::TestSupportExt as _;

pub(super) struct ProjectHomeViewInput<'a> {
    pub(super) model: Option<&'a ProjectHomeModel>,
    pub(super) fallback_project_name: Option<&'a str>,
    pub(super) project_id: Option<ProjectId>,
    pub(super) scroll: &'a gpui::ScrollHandle,
    pub(super) view: gpui::WeakEntity<super::project_home_view::ProjectHomeView>,
    pub(super) row_focus: &'a std::collections::HashMap<ProjectHomeRow, gpui::FocusHandle>,
    pub(super) missions: &'a super::project_missions_rendering::MissionRows,
    pub(super) completed_results:
        Option<&'a gpui::Entity<super::completed_results::CompletedResults>>,
    pub(super) lead_read_failure: Option<&'a std::rc::Rc<super::project_events::LeadReadFailure>>,
    pub(super) lead_read_busy: bool,
    pub(super) stop_team: super::stop_team::StopTeamState,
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
                        let message = format!(
                            "Couldn’t connect MCP server {}. {}",
                            failure.server, failure.reason
                        );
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
    page_frame("project-home-scroll", input.scroll, None, content, cx).into_any_element()
}

/// The scrolling page frame of a project or result page.
pub(super) fn page_frame(
    id: &'static str,
    scroll: &gpui::ScrollHandle,
    back: Option<gpui_component::button::Button>,
    content: impl IntoElement,
    cx: &gpui::App,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_1()
        .h_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .bg(cx.hull_theme().bg)
        .child(page_column(back, content))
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
            |header| header.children(metadata),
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
    let delivered = input.completed_results.and_then(|results| {
        super::project_completed_work_rendering::delivered_section(
            results,
            Some(model),
            input.scroll,
            window,
            cx,
        )
    });
    if model.shows_unavailable_folder_recovery() {
        return sections.children(delivered);
    }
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
            super::project_active_work_rendering::project_home_active_work(
                model,
                input.scroll,
                shell,
                window,
                cx,
            ),
        );
    let missions =
        super::project_missions_rendering::project_home_missions(model, input, shell, window, cx);
    sections.children(missions).children(delivered)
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
                action_button(retry_id, ActionVariant::Default, ActionSize::Small)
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
