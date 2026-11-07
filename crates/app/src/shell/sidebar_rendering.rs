#[allow(clippy::wildcard_imports)]
use super::*;
use gpui_component::menu::ContextMenuExt as _;

mod missions;
mod needs_you;
use missions::mission_sidebar_section;
use needs_you::needs_you_sidebar_section;

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(super) fn project_list_rows(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    projects: &[hull_runtime::ProjectListItem],
    selected_project: Option<hull_core::ProjectId>,
    loading: bool,
    error: bool,
    next_offset: Option<usize>,
    command_busy: bool,
    open_menu: Option<ProjectId>,
    notice: Option<&str>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    seats: &[AppSeat],
    project_home: Option<&crate::project_home::ProjectHomeModel>,
    sidebar_width: f32,
    selection: &SidebarSelection,
) -> impl IntoElement {
    let theme = *theme;
    let mut rows = div().w_full().flex().flex_col().child(
        h_flex()
            .group("projects-header")
            .w_full()
            .h(px(24.))
            .mt(px(8.))
            .px(px(crate::sidebar::GROUP_PAD_X))
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_faint)
            .child("PROJECTS")
            .when(!loading, |this| {
                let weak = shell.clone();
                this.child(
                    Button::new("new-project")
                        .icon(IconName::Plus)
                        .small()
                        .ghost()
                        .opacity(0.)
                        .group_hover("projects-header", |style| style.opacity(1.))
                        .focus(|style| style.opacity(1.))
                        .disabled(command_busy)
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, AppShell::create_project_from_picker);
                        }),
                )
            }),
    );
    if loading && projects.is_empty() {
        rows = rows.children([140., 104.].map(|width| {
            div()
                .h(px(PROJECT_LIST_ROW_HEIGHT))
                .pl(px(34.))
                .flex()
                .items_center()
                .child(
                    div()
                        .w(px(width))
                        .h(px(META_SIZE))
                        .bg(theme.skeleton_fill()),
                )
        }));
    } else if error && projects.is_empty() {
        let weak = shell.clone();
        rows = rows.child(
            h_flex()
                .px(px(16.))
                .py(px(8.))
                .gap(px(8.))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Could not load projects")
                .child(
                    Button::new("retry-project-list")
                        .label("Retry")
                        .small()
                        .ghost()
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, AppShell::retry_project_list);
                        }),
                ),
        );
    } else if projects.is_empty() && !loading && !error {
        rows = rows.child(projects_status("No projects yet", &theme));
    }
    for project in projects {
        let project_id = project.id;
        let project_name = project.name.clone();
        let active = project.archived_at.is_none();
        let is_current_project = active && selected_project == Some(project_id);
        let project_needs_you_count = project_home
            .filter(|home| home.project == project_id)
            .and_then(crate::project_home::ProjectHomeModel::exact_visible_needs_you_count);
        let project_root_copy = project_home
            .filter(|home| home.project == project_id)
            .and_then(project_root_sidebar_copy);
        let project_accessibility_label = match project_root_copy {
            Some((message, guidance)) => {
                format!("Project {}. {message}. {guidance}", project.name)
            }
            None => format!("Project {}", project.name),
        };
        let selected = is_current_project
            && (selection.destination == super::AppDestination::ProjectHome
                || matches!(
                    selection.destination,
                    super::AppDestination::ProjectScope(scope) if scope.project() == project_id
                ));
        let weak_select = shell.clone();
        let row_group = format!("project-row-group-{project_id:?}");
        let row =
            crate::hull_row::HullRow::new(format!("project-row-container-{project_id:?}"), &theme)
                .selected(selected)
                .group(row_group.clone())
                .w(px(sidebar_width))
                .h(px(PROJECT_LIST_ROW_HEIGHT))
                .items_center()
                .child(
                    Button::new(format!("project-row-{project_id:?}"))
                        .ghost()
                        .h(px(PROJECT_LIST_ROW_HEIGHT))
                        .flex_1()
                        .min_w_0()
                        .px(px(crate::sidebar::ROW_PAD_X))
                        .text_size(px(BODY_SIZE))
                        .justify_start()
                        .focus_visible(crate::theme::inset_focus_ring(&theme))
                        .accessibility_label(project_accessibility_label)
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap(px(crate::sidebar::STATUS_GAP))
                                .child(
                                    Icon::new(IconName::Folder)
                                        .size(px(16.))
                                        .text_color(theme.text_faint),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(if is_current_project {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .child(project.name.clone())
                                        .when(!active, |this| this.text_color(theme.text_muted)),
                                )
                                .when_some(
                                    project_needs_you_count.filter(|count| *count > 0),
                                    |this, count| this.child(sidebar_tree_count(count, &theme)),
                                ),
                        )
                        .on_click(move |event, window, cx| {
                            let _ = weak_select.update(cx, |shell, cx| {
                                if event.click_count() == 2 {
                                    shell.rename_project(project_id, window, cx);
                                } else if active {
                                    shell.switch_project(project_id, project_name.clone(), cx);
                                }
                            });
                        }),
                );
        let menu = super::sidebar_project_menu::ProjectMenuPresentation {
            project_id,
            active,
            command_busy,
            open_menu,
            selected,
            row_group: &row_group,
        };
        let actions = menu.actions();
        let row = row.child(div().flex_none().mr(px(crate::theme::spacing::XS)).child(
            super::sidebar_project_menu::project_actions_button(menu, &theme, shell),
        ));
        let weak = shell.clone();
        let row = div()
            .id(format!("project-row-context-menu-{project_id:?}"))
            .w(px(sidebar_width))
            .h(px(PROJECT_LIST_ROW_HEIGHT))
            .child(row)
            .context_menu(move |menu, _, _| {
                super::sidebar_project_menu::project_actions_menu(menu, actions, weak.clone())
            });
        rows = rows.child(row);
        if is_current_project {
            let current_home = project_home.filter(|home| home.project == project_id);
            rows = rows.child(project_sidebar_tree(
                window,
                cx,
                current_home,
                seats,
                sidebar_width,
                &theme,
                selection,
                shell,
            ));
        }
    }
    if let Some(notice) = notice {
        rows = rows.child(projects_status(notice, &theme));
    }
    if error && !projects.is_empty() {
        let weak = shell.clone();
        rows = rows.child(
            h_flex()
                .px(px(16.))
                .py(px(6.))
                .gap(px(8.))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Could not load more projects")
                .child(
                    Button::new("retry-project-page")
                        .label("Retry")
                        .small()
                        .ghost()
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, AppShell::retry_project_list);
                        }),
                ),
        );
    } else if next_offset.is_some() {
        let weak = shell.clone();
        rows = rows.child(
            Button::new("load-more-projects")
                .label(if loading {
                    "Loading more…"
                } else {
                    "Load more projects"
                })
                .small()
                .ghost()
                .disabled(loading || command_busy)
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, AppShell::request_more_projects);
                }),
        );
    }
    rows
}

pub(super) fn project_navigation_rows(
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    selection: &SidebarSelection,
    has_project: bool,
) -> impl IntoElement {
    let weak_routines = shell.clone();
    let routines = crate::hull_row::HullRow::new("project-routines", theme)
        .selected(selection.destination == super::AppDestination::Routines)
        .h(px(crate::theme::SIDEBAR_NAV_ROW_HEIGHT))
        .w_full()
        .items_center()
        .px(px(crate::sidebar::ROW_PAD_X))
        .py_0()
        .gap_x(px(8.))
        .text_size(px(BODY_SIZE))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(crate::sidebar::STATUS_GAP))
                .child(
                    div()
                        .w(px(crate::sidebar::STATUS_SLOT))
                        .flex_shrink_0()
                        .flex()
                        .justify_center()
                        .child(
                            Icon::new(IconName::Calendar)
                                .size(px(crate::theme::SIDEBAR_NAV_ICON_SIZE)),
                        ),
                )
                .child(div().min_w_0().truncate().child("Routines")),
        )
        .on_click(move |_, window, cx| {
            let _ = weak_routines.update(cx, |shell, cx| shell.open_routines(window, cx));
        });
    let weak_user_model = shell.clone();
    let user_model = crate::hull_row::HullRow::new("project-user-model", theme)
        .selected(has_project && selection.destination == super::AppDestination::UserModel)
        .h(px(crate::theme::SIDEBAR_NAV_ROW_HEIGHT))
        .w_full()
        .items_center()
        .px(px(crate::sidebar::ROW_PAD_X))
        .py_0()
        .gap_x(px(8.))
        .text_size(px(BODY_SIZE))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(crate::sidebar::STATUS_GAP))
                .child(
                    div()
                        .w(px(crate::sidebar::STATUS_SLOT))
                        .flex_shrink_0()
                        .flex()
                        .justify_center()
                        .child(
                            Icon::new(IconName::CircleUser)
                                .size(px(crate::theme::SIDEBAR_NAV_ICON_SIZE)),
                        ),
                )
                .child(div().min_w_0().truncate().child("What Hull has learned")),
        )
        .when(!has_project, |row| {
            row.tooltip("Select a project to view what Hull has learned")
        })
        .on_click(move |_, window, cx| {
            if has_project {
                let _ = weak_user_model.update(cx, |shell, cx| shell.open_user_model(window, cx));
            }
        });
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(crate::theme::SIDEBAR_HEADER_HEIGHT))
                .mt(px(spacing::SM))
                .px(px(crate::theme::SIDEBAR_HEADER_INSET_X))
                .flex()
                .items_center()
                .text_size(px(LABEL_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_faint)
                .child("TOOLS"),
        )
        .child(routines)
        .child(user_model)
}

#[allow(clippy::too_many_arguments)]
fn project_sidebar_tree(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    home: Option<&crate::project_home::ProjectHomeModel>,
    seats: &[AppSeat],
    sidebar_width: f32,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let Some(home) = home else {
        return div()
            .w_full()
            .flex()
            .flex_col()
            .child(sidebar_tree_status("Loading project sections…", theme));
    };

    let status_unconfirmed = home.folder_issue.is_some() || home.recovery_issue.is_some();
    let unconfirmed_seat_ids = match &home.seats {
        crate::project_home::ProjectHomeSection::Ready(seats) => seats
            .iter()
            .filter(|seat| {
                matches!(
                    seat.view.current_run,
                    hull_core::ViewAvailability::Available(Some(_))
                ) && seat.view.delivery.execution != hull_core::ExecutionState::Active
            })
            .map(|seat| seat.view.seat.to_string())
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let sidebar_seats =
        sidebar_seats_for_unconfirmed_status(seats, status_unconfirmed, &unconfirmed_seat_ids);

    let root_status = project_root_sidebar_status(home, theme);
    div()
        .w_full()
        .flex()
        .flex_col()
        .when_some(root_status, gpui::ParentElement::child)
        .child(needs_you_sidebar_section(
            home,
            theme,
            shell,
            selection.destination == super::AppDestination::ProjectHome,
        ))
        .child(mission_sidebar_section(
            window, cx, home, theme, selection, shell,
        ))
        .child(seats_sidebar_section(
            home,
            &sidebar_seats,
            sidebar_width,
            theme,
            selection,
            shell,
        ))
}

fn project_root_sidebar_status(
    home: &crate::project_home::ProjectHomeModel,
    theme: &Theme,
) -> Option<AnyElement> {
    let (message, _) = project_root_sidebar_copy(home)?;

    Some(
        h_flex()
            .id("project-root-sidebar-status")
            .debug_selector(|| "project-root-sidebar-status".to_owned())
            .role(gpui::Role::Status)
            .w_full()
            .h(px(SEAT_ROW_HEIGHT))
            .pl(px(36.))
            .gap(px(crate::sidebar::STATUS_GAP))
            .items_center()
            .text_size(px(LABEL_SIZE))
            .text_color(theme.status_waiting)
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(12.))
                    .text_color(theme.status_waiting),
            )
            .child(div().min_w_0().truncate().child(message))
            .into_any_element(),
    )
}

fn project_root_sidebar_copy(
    home: &crate::project_home::ProjectHomeModel,
) -> Option<(&'static str, &'static str)> {
    use crate::shell::runtime_data::ProjectRecoveryIssue;

    let copy = match home.root_recovery_issue? {
        ProjectRecoveryIssue::MissingRoot if home.root_recovery_path.is_some() => (
            "Project folder not found",
            "Select the project above to open Project Home and try again.",
        ),
        ProjectRecoveryIssue::MissingRoot => (
            "Project folder not saved",
            "Select the project above to open Project Home for recovery options.",
        ),
        ProjectRecoveryIssue::RootUnavailable => (
            "Project folder unavailable",
            "Select the project above to open Project Home for recovery steps.",
        ),
        ProjectRecoveryIssue::ContextUnavailable | ProjectRecoveryIssue::StartupRecoveryPaused => {
            return None;
        }
    };
    Some(copy)
}

pub(super) fn sidebar_seats_for_unconfirmed_status(
    seats: &[AppSeat],
    status_unconfirmed: bool,
    unconfirmed_seat_ids: &[String],
) -> Vec<AppSeat> {
    seats
        .iter()
        .cloned()
        .map(|mut seat| {
            if status_unconfirmed || unconfirmed_seat_ids.iter().any(|id| id == &seat.id) {
                seat.status = AppSeatStatus::Unknown;
                seat.age.clear();
                "Live status unconfirmed".clone_into(&mut seat.activity_detail);
                seat.current_task = seat
                    .current_task
                    .map(|task| format!("Recorded task: {task}"));
            }
            seat
        })
        .collect()
}

fn seats_sidebar_section(
    home: &crate::project_home::ProjectHomeModel,
    seats: &[AppSeat],
    sidebar_width: f32,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    use crate::project_home::ProjectHomeSection;

    let mut section = div().w_full().flex().flex_col();
    match (&home.pods, &home.seats) {
        (ProjectHomeSection::Loading, _) | (_, ProjectHomeSection::Loading) => {
            section = section.child(sidebar_tree_status("Loading seats…", theme));
        }
        (ProjectHomeSection::Failed(_), ProjectHomeSection::Ready(_)) => {
            section = section.child(sidebar_tree_group_heading("Seats", theme));
            let flat_seats = seats.iter().cloned().enumerate().collect::<Vec<_>>();
            section = section.child(sidebar_seat_roster(
                &flat_seats,
                sidebar_width,
                theme,
                selection,
                shell,
            ));
        }
        (_, ProjectHomeSection::Failed(_)) => {
            section = section.child(sidebar_tree_status("Seats unavailable", theme));
        }
        (ProjectHomeSection::Ready(pods), ProjectHomeSection::Ready(project_seats)) => {
            if pods.len() > 1 {
                for pod in pods {
                    let grouped = project_seats
                        .iter()
                        .filter(|seat| seat.pod == Some(pod.id))
                        .filter_map(|seat| {
                            seats
                                .iter()
                                .enumerate()
                                .find(|(_, item)| item.id == seat.view.seat.to_string())
                                .map(|(index, item)| (index, item.clone()))
                        })
                        .collect::<Vec<_>>();
                    if grouped.is_empty() {
                        continue;
                    }
                    section = section.child(sidebar_tree_group_heading(&pod.name, theme));
                    section = section.child(sidebar_seat_roster(
                        &grouped,
                        sidebar_width,
                        theme,
                        selection,
                        shell,
                    ));
                }
                let ungrouped = project_seats
                    .iter()
                    .filter(|seat| seat.pod.is_none())
                    .filter_map(|seat| {
                        seats
                            .iter()
                            .enumerate()
                            .find(|(_, item)| item.id == seat.view.seat.to_string())
                            .map(|(index, item)| (index, item.clone()))
                    })
                    .collect::<Vec<_>>();
                if !ungrouped.is_empty() {
                    section = section.child(sidebar_tree_group_heading("Ungrouped", theme));
                    section = section.child(sidebar_seat_roster(
                        &ungrouped,
                        sidebar_width,
                        theme,
                        selection,
                        shell,
                    ));
                }
            } else if !seats.is_empty() {
                section = section.child(sidebar_tree_group_heading("Seats", theme));
                let flat_seats = seats.iter().cloned().enumerate().collect::<Vec<_>>();
                section = section.child(sidebar_seat_roster(
                    &flat_seats,
                    sidebar_width,
                    theme,
                    selection,
                    shell,
                ));
            }
        }
    }
    section
}

pub(super) fn sidebar_tree_group_heading(label: &str, theme: &Theme) -> impl IntoElement {
    h_flex()
        .w_full()
        .h(px(24.))
        .mt(px(6.))
        .pl(px(36.))
        .pr(px(12.))
        .items_center()
        .text_size(px(LABEL_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_faint)
        .child(label.to_owned())
}

pub(super) fn sidebar_tree_count(count: impl std::fmt::Display, theme: &Theme) -> impl IntoElement {
    div()
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_muted)
        .child(count.to_string())
}

pub(super) fn sidebar_tree_status(message: &str, theme: &Theme) -> impl IntoElement {
    div()
        .w_full()
        .h(px(SEAT_ROW_HEIGHT))
        .pl(px(36.))
        .flex()
        .items_center()
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_muted)
        .child(message.to_owned())
}
