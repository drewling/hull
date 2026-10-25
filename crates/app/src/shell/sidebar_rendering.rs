#[allow(clippy::wildcard_imports)]
use super::*;

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(super) fn project_list_rows(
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
        rows = rows.children((0..3).map(|index| {
            div()
                .h(px(SEAT_ROW_HEIGHT))
                .px(px(16.))
                .flex()
                .items_center()
                .child(
                    div()
                        .w(px(if index == 0 { 108. } else { 146. }))
                        .h(px(10.))
                        .rounded(px(CONTROL_RADIUS))
                        .bg(theme.hover),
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
    for (index, project) in projects.iter().enumerate() {
        let project_id = project.id;
        let project_name = project.name.clone();
        let active = project.archived_at.is_none();
        let selected = active && selected_project == Some(project_id);
        let weak_select = shell.clone();
        let weak_menu = shell.clone();
        let menu_is_open = open_menu == Some(project_id);
        let row = theme.list_row(
            h_flex()
                .id(("project-row-container", index))
                .group(format!("project-row-group-{index}"))
                .w(px(sidebar_width))
                .h(px(28.))
                .rounded(px(CONTROL_RADIUS))
                .child(
                    Button::new(("project-row", index))
                        .ghost()
                        .h(px(28.))
                        .flex_1()
                        .min_w_0()
                        .px(px(crate::sidebar::ROW_PAD_X))
                        .rounded(px(CONTROL_RADIUS))
                        .text_size(px(BODY_SIZE))
                        .justify_start()
                        .focus(|style| style.border_1().border_color(theme.focus))
                        .accessibility_label(format!("Project {}", project.name))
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
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(project.name.clone())
                                        .when(!active, |this| this.text_color(theme.text_muted)),
                                ),
                        )
                        .on_click(move |_, _, cx| {
                            let _ = weak_select.update(cx, |shell, cx| {
                                if active {
                                    shell.switch_project(project_id, project_name.clone(), cx);
                                }
                            });
                        }),
                ),
            selected,
        );
        let row = row.child(
            Button::new(format!("project-menu-{index}"))
                .icon(IconName::Ellipsis)
                .flex_none()
                .accessibility_label("Project actions")
                .tooltip("Project actions")
                .small()
                .ghost()
                .rounded(px(CONTROL_RADIUS))
                .disabled(command_busy)
                .group_hover(format!("project-row-group-{index}"), |style| {
                    style.opacity(1.)
                })
                .focus(|style| style.opacity(1.))
                .opacity(if menu_is_open || selected { 1. } else { 0. })
                .on_click(move |_, _, cx| {
                    let _ = weak_menu.update(cx, |shell, cx| {
                        shell.project_menu = if shell.project_menu == Some(project_id) {
                            None
                        } else {
                            Some(project_id)
                        };
                        cx.notify();
                    });
                }),
        );
        rows = rows.child(row);
        if selected && !seats.is_empty() {
            rows = rows.child(sidebar_seat_roster(
                seats,
                sidebar_width,
                &theme,
                selection,
                shell,
            ));
        }
        if selected {
            let weak_routines = shell.clone();
            rows = rows.child(
                theme.list_row(
                    h_flex()
                        .id("project-routines")
                        .h(px(SEAT_ROW_HEIGHT))
                        .w_full()
                        .px(px(crate::sidebar::ROW_PAD_X))
                        .py_0()
                        .gap_x(px(8.))
                        .rounded(px(CONTROL_RADIUS))
                        .text_size(px(BODY_SIZE))
                        .focus(|style| style.border_1().border_color(theme.focus))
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
                                        .child(Icon::new(IconName::Calendar).size(px(16.))),
                                )
                                .child(div().min_w_0().truncate().child("Routines")),
                        )
                        .on_click(move |_, window, cx| {
                            let _ = weak_routines
                                .update(cx, |shell, cx| shell.open_routines(window, cx));
                        }),
                    selection.destination == super::AppDestination::Routines,
                ),
            );
            let weak_user_model = shell.clone();
            rows = rows.child(
                theme.list_row(
                    h_flex()
                        .id("project-user-model")
                        .h(px(SEAT_ROW_HEIGHT))
                        .w_full()
                        .px(px(crate::sidebar::ROW_PAD_X))
                        .py_0()
                        .gap_x(px(8.))
                        .rounded(px(CONTROL_RADIUS))
                        .text_size(px(BODY_SIZE))
                        .focus(|style| style.border_1().border_color(theme.focus))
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
                                        .child(Icon::new(IconName::CircleUser).size(px(16.))),
                                )
                                .child(div().min_w_0().truncate().child("What Hull has learned")),
                        )
                        .on_click(move |_, window, cx| {
                            let _ = weak_user_model
                                .update(cx, |shell, cx| shell.open_user_model(window, cx));
                        }),
                    selection.destination == super::AppDestination::UserModel,
                ),
            );
        }
        if menu_is_open {
            let weak = shell.clone();
            let rename = Button::new(format!("rename-project-{index}"))
                .label("Rename")
                .small()
                .ghost()
                .disabled(command_busy)
                .on_click(move |_, window, cx| {
                    let _ =
                        weak.update(cx, |shell, cx| shell.rename_project(project_id, window, cx));
                });
            let weak = shell.clone();
            let state_action = if active { "Archive" } else { "Restore" };
            let archive = Button::new(format!("archive-project-{index}"))
                .label(state_action)
                .small()
                .ghost()
                .disabled(command_busy)
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.project_menu = None;
                        shell.submit_project_command(
                            RuntimeCommand::ArchiveProject {
                                command_id: CommandId::new(),
                                project: project_id,
                                archived: active,
                            },
                            None,
                            cx,
                        );
                    });
                });
            let active_ids = projects
                .iter()
                .filter(|item| item.archived_at.is_none())
                .map(|item| item.id)
                .collect::<Vec<_>>();
            let position = active_ids.iter().position(|id| *id == project_id);
            let weak = shell.clone();
            let move_up = position
                .and_then(|position| position.checked_sub(1).map(|before| (before, position)))
                .map(|(before, _)| {
                    let before_project = active_ids[before];
                    Button::new(format!("project-up-{index}"))
                        .label("Move up")
                        .small()
                        .ghost()
                        .disabled(command_busy)
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                shell.project_menu = None;
                                shell.submit_project_command(
                                    RuntimeCommand::ReorderProject {
                                        command_id: CommandId::new(),
                                        project: project_id,
                                        before: Some(before_project),
                                    },
                                    None,
                                    cx,
                                );
                            });
                        })
                });
            let weak = shell.clone();
            let move_down = position
                .and_then(|position| (position + 1 < active_ids.len()).then_some(position))
                .map(|position| {
                    let before = active_ids.get(position + 2).copied();
                    Button::new(format!("project-down-{index}"))
                        .label("Move down")
                        .small()
                        .ghost()
                        .disabled(command_busy)
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                shell.project_menu = None;
                                shell.submit_project_command(
                                    RuntimeCommand::ReorderProject {
                                        command_id: CommandId::new(),
                                        project: project_id,
                                        before,
                                    },
                                    None,
                                    cx,
                                );
                            });
                        })
                });
            rows = rows.child(
                h_flex()
                    .pl(px(32.))
                    .gap(px(4.))
                    .children(move_up)
                    .child(rename)
                    .children(move_down)
                    .child(archive),
            );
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
