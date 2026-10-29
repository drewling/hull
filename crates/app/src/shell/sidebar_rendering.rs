use super::sidebar_keyboard::{self, SidebarKeyboardTraversal};
#[allow(clippy::wildcard_imports)]
use super::*;
use gpui::{InteractiveElement, StatefulInteractiveElement};
use gpui_component::{Selectable, scroll::ScrollableElement};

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
    let scroll_handle = window
        .use_keyed_state("project-sidebar-list-scroll", cx, |_, _| {
            gpui::ScrollHandle::new()
        })
        .read(cx)
        .clone();
    let theme = *theme;
    let mut rows = div()
        .id("project-sidebar-list")
        .w_full()
        .flex()
        .flex_col()
        .when(selection.project_overlay_open, |rows| {
            rows.flex_1()
                .min_h_0()
                .track_scroll(&scroll_handle)
                .overflow_y_scroll()
                .pt(px(crate::theme::SIDEBAR_TREE_VIEWPORT_TOP_INSET))
                .pb(px(crate::theme::SIDEBAR_TREE_VIEWPORT_BOTTOM_INSET))
        })
        .child(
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
                    let project_focus = selection.project_tree_focus.clone();
                    this.child(
                        Button::new("new-project")
                            .icon(IconName::Plus)
                            .small()
                            .ghost()
                            .opacity(0.)
                            .group_hover("projects-header", |style| style.opacity(1.))
                            .focus(|style| style.opacity(1.))
                            .accessibility_label("New project")
                            .tooltip("New project. Press Tab to focus.")
                            .disabled(command_busy)
                            .on_key_down(move |event, window, cx| {
                                if event.is_held || event.keystroke.key != "down" {
                                    return;
                                }
                                project_focus.focus(window, cx);
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, AppShell::create_project_from_picker);
                            }),
                    )
                }),
        );
    let tree_focus_project = projects
        .iter()
        .find(|project| project.archived_at.is_none() && selected_project == Some(project.id))
        .or_else(|| {
            projects
                .iter()
                .find(|project| project.archived_at.is_none())
        })
        .map(|project| project.id);
    let keyboard_traversal = SidebarKeyboardTraversal::default();
    if loading && projects.is_empty() {
        rows = rows.children((0..3).map(|_| {
            div()
                .h(px(PROJECT_LIST_ROW_HEIGHT))
                .px(px(16.))
                .flex()
                .items_center()
                .child(div().w(px(140.)).h(px(META_SIZE)).bg(theme.hover))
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
    let mut scroll_index: usize = 1;
    for (index, project) in projects.iter().enumerate() {
        let row_scroll_index = scroll_index;
        let is_current_project =
            project.archived_at.is_none() && selected_project == Some(project.id);
        let tree_visible = is_current_project
            && (!selection.project_overlay_open || selection.project_tree_expanded);
        let tree_scroll_start = row_scroll_index + 1;
        let project_id = project.id;
        let project_name = project.name.clone();
        let active = project.archived_at.is_none();
        let is_current_project = active && selected_project == Some(project_id);
        let selected = is_current_project
            && (selection.destination == super::AppDestination::ProjectHome
                || matches!(
                    selection.destination,
                    super::AppDestination::ProjectScope(scope) if scope.project() == project_id
                ));
        let weak_select = shell.clone();
        let weak_menu = shell.clone();
        let menu_is_open = open_menu == Some(project_id);
        let project_overlay_open = selection.project_overlay_open;
        let row = crate::hull_row::HullRow::new(("project-row-container", index), &theme)
            .selected(selected)
            .rounded(px(CONTROL_RADIUS))
            .group(format!("project-row-group-{index}"))
            .w(px(sidebar_width))
            .h(px(PROJECT_LIST_ROW_HEIGHT))
            .items_center()
            .child(
                Button::new(("project-row", index))
                    .ghost()
                    .tab_stop(false)
                    .h(px(PROJECT_LIST_ROW_HEIGHT))
                    .flex_1()
                    .min_w_0()
                    .px(px(crate::sidebar::ROW_PAD_X))
                    .text_size(px(BODY_SIZE))
                    .justify_start()
                    .focus_visible(|style| {
                        style.shadow(vec![
                            gpui::BoxShadow::new(gpui::px(0.), gpui::px(0.), theme.focus.into())
                                .spread_radius(gpui::px(1.))
                                .inset(),
                        ])
                    })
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
                                    .font_weight(if is_current_project {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .child(project.name.clone())
                                    .when(!active, |this| this.text_color(theme.text_muted)),
                            ),
                    )
                    .on_click(move |_, window, cx| {
                        let _ = weak_select.update(cx, |shell, cx| {
                            if active {
                                shell.switch_project(project_id, project_name.clone(), cx);
                                if let Some(trigger_focus) =
                                    shell.project_overlay_return_focus.take()
                                {
                                    shell.project_overlay_open = false;
                                    trigger_focus.focus(window, cx);
                                    cx.notify();
                                }
                            }
                        });
                    }),
            );
        let mut row = row.child(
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
        let focus = if tree_focus_project == Some(project_id) {
            selection.project_tree_focus.clone()
        } else {
            window
                .use_keyed_state(
                    format!("sidebar-project-focus-{project_id}"),
                    cx,
                    |_, cx| cx.focus_handle(),
                )
                .read(cx)
                .clone()
        };
        let rail_focus = selection.project_rail_focus.clone();
        let row_scroll_handle = scroll_handle.clone();
        let project_traversal = keyboard_traversal.clone();
        let keyboard_traversal_for_key = project_traversal.clone();
        row = row.track_focus(&focus).focusable();
        let row = {
            let weak_keyboard = shell.clone();
            let project_name = project.name.clone();
            let row_focus = focus.clone();
            div()
                .w_full()
                .on_key_down(move |event, window, cx| {
                    if event.is_held || !row_focus.is_focused(window) {
                        return;
                    }
                    if project_overlay_open && matches!(event.keystroke.key.as_str(), "up" | "down")
                    {
                        let _ = weak_keyboard.update(cx, AppShell::clear_keyboard_navigation);
                    }
                    match event.keystroke.key.as_str() {
                        "up" if active && project_overlay_open => {
                            window.focus_prev(cx);
                            row_scroll_handle.scroll_to_item(row_scroll_index);
                        }
                        "up" => {
                            window.focus_prev(cx);
                            row_scroll_handle.scroll_to_item(row_scroll_index);
                        }
                        "down" => {
                            if active && project_overlay_open {
                                if let Some(next_focus) = keyboard_traversal_for_key.first() {
                                    next_focus.focus(window, cx);
                                    if let Some(first_index) =
                                        keyboard_traversal_for_key.first_scroll_index()
                                    {
                                        row_scroll_handle.scroll_to_item(first_index);
                                    }
                                } else {
                                    window.focus_next(cx);
                                    row_scroll_handle.scroll_to_item(row_scroll_index);
                                }
                            } else {
                                window.focus_next(cx);
                                row_scroll_handle.scroll_to_item(row_scroll_index + 1);
                            }
                        }
                        "right" => {
                            if active && project_overlay_open {
                                let _ = weak_keyboard.update(cx, |shell, cx| {
                                    if shell.project_tree_expanded {
                                        window.focus_next(cx);
                                    } else {
                                        shell.project_tree_expanded = true;
                                        cx.notify();
                                    }
                                });
                            } else {
                                window.focus_next(cx);
                            }
                        }
                        "left" => {
                            if active && project_overlay_open {
                                let _ = weak_keyboard.update(cx, |shell, cx| {
                                    if shell.project_tree_expanded {
                                        shell.project_tree_expanded = false;
                                        cx.notify();
                                    } else {
                                        rail_focus.focus(window, cx);
                                    }
                                });
                            }
                        }
                        "enter" | "return" if active => {
                            let name = project_name.clone();
                            let _ = weak_keyboard.update(cx, |shell, cx| {
                                shell.switch_project(project_id, name, cx);
                                if let Some(trigger_focus) =
                                    shell.project_overlay_return_focus.take()
                                {
                                    shell.project_overlay_open = false;
                                    trigger_focus.focus(window, cx);
                                    cx.notify();
                                }
                            });
                        }
                        _ => return,
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .child(row)
                .into_any_element()
        };
        rows = rows.child(row);
        scroll_index += 1;
        if tree_visible {
            let current_home = project_home.filter(|home| home.project == project_id);
            let mut tree_rows = project_sidebar_tree(
                window,
                cx,
                current_home,
                seats,
                sidebar_width,
                &theme,
                selection,
                shell,
                &scroll_handle,
                tree_scroll_start,
                row_scroll_index,
                &project_traversal,
            );
            let navigation_scroll_index = tree_scroll_start + tree_rows.len();
            tree_rows.push(
                project_navigation_rows(
                    window,
                    cx,
                    &theme,
                    shell,
                    selection,
                    &scroll_handle,
                    &project_traversal,
                    navigation_scroll_index,
                    &focus,
                    row_scroll_index,
                )
                .into_any_element(),
            );
            scroll_index += tree_rows.len();
            rows = rows.children(tree_rows);
        }
        if menu_is_open {
            scroll_index += 1;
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
    // ScrollbarLayer is a child too. Append it after the indexed content so
    // keyboard targets address rows rather than the preceding scrollbar layer.
    rows.when(selection.project_overlay_open, |rows| {
        rows.vertical_scrollbar(&scroll_handle)
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn project_navigation_rows(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    selection: &SidebarSelection,
    scroll_handle: &gpui::ScrollHandle,
    traversal: &SidebarKeyboardTraversal,
    scroll_index: usize,
    parent_focus: &gpui::FocusHandle,
    parent_scroll_index: usize,
) -> impl IntoElement {
    let routines_focus = window
        .use_keyed_state("sidebar-project-routines-focus", cx, |_, cx| {
            cx.focus_handle()
        })
        .read(cx)
        .clone();
    let routines_position =
        traversal.register(routines_focus.clone(), scroll_index, "project-routines");
    let weak_routines = shell.clone();
    let routines_row = crate::hull_row::HullRow::new("project-routines", theme)
        .track_focus(&routines_focus)
        .focusable()
        .selected(selection.destination == super::AppDestination::Routines)
        .h(px(SEAT_ROW_HEIGHT))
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
                        .child(Icon::new(IconName::Calendar).size(px(16.))),
                )
                .child(div().min_w_0().truncate().child("Routines")),
        )
        .on_click(move |_, window, cx| {
            let _ = weak_routines.update(cx, |shell, cx| shell.open_routines(window, cx));
        });
    let routines = sidebar_keyboard::traversal_wrapper(
        routines_row,
        routines_position,
        scroll_handle,
        traversal,
        parent_focus,
        parent_scroll_index,
        shell,
    );
    let user_model_focus = window
        .use_keyed_state("sidebar-project-user-model-focus", cx, |_, cx| {
            cx.focus_handle()
        })
        .read(cx)
        .clone();
    let user_model_position =
        traversal.register(user_model_focus.clone(), scroll_index, "project-user-model");
    let weak_user_model = shell.clone();
    let user_model_row = crate::hull_row::HullRow::new("project-user-model", theme)
        .track_focus(&user_model_focus)
        .focusable()
        .selected(selection.destination == super::AppDestination::UserModel)
        .h(px(SEAT_ROW_HEIGHT))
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
                        .child(Icon::new(IconName::CircleUser).size(px(16.))),
                )
                .child(div().min_w_0().truncate().child("What Hull has learned")),
        )
        .on_click(move |_, window, cx| {
            let _ = weak_user_model.update(cx, |shell, cx| shell.open_user_model(window, cx));
        });
    let user_model = sidebar_keyboard::traversal_wrapper(
        user_model_row,
        user_model_position,
        scroll_handle,
        traversal,
        parent_focus,
        parent_scroll_index,
        shell,
    );
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(routines)
        .child(user_model)
}

pub(super) fn sidebar_unconfirmed_seat_state(
    home: Option<&crate::project_home::ProjectHomeModel>,
) -> (bool, Vec<String>) {
    let Some(home) = home else {
        return (false, Vec::new());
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
            .collect(),
        _ => Vec::new(),
    };
    (status_unconfirmed, unconfirmed_seat_ids)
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
    scroll_handle: &gpui::ScrollHandle,
    tree_scroll_start: usize,
    parent_scroll_index: usize,
    traversal: &SidebarKeyboardTraversal,
) -> Vec<AnyElement> {
    let Some(home) = home else {
        return vec![sidebar_tree_status("Loading project sections…", theme).into_any_element()];
    };

    let (status_unconfirmed, unconfirmed_seat_ids) = sidebar_unconfirmed_seat_state(Some(home));
    let sidebar_seats =
        sidebar_seats_for_unconfirmed_status(seats, status_unconfirmed, &unconfirmed_seat_ids);

    let mut rows = needs_you_sidebar_section(
        window,
        cx,
        home,
        theme,
        shell,
        scroll_handle,
        tree_scroll_start,
        &selection.project_tree_focus,
        parent_scroll_index,
        traversal,
    );
    let mission_start = tree_scroll_start + rows.len();
    rows.extend(mission_sidebar_section(
        window,
        cx,
        home,
        theme,
        selection,
        shell,
        scroll_handle,
        mission_start,
        &selection.project_tree_focus,
        parent_scroll_index,
        traversal,
    ));
    let seat_rows = seats_sidebar_section(
        window,
        cx,
        home,
        &sidebar_seats,
        sidebar_width,
        theme,
        selection,
        shell,
        traversal,
        tree_scroll_start + rows.len(),
    );
    for seat_row in seat_rows {
        let seat_index = tree_scroll_start + rows.len();
        if let Some(position) = traversal.position_for_scroll_index(seat_index) {
            rows.push(sidebar_keyboard::traversal_wrapper(
                seat_row,
                position,
                scroll_handle,
                traversal,
                &selection.project_tree_focus,
                parent_scroll_index,
                shell,
            ));
        } else {
            rows.push(seat_row);
        }
    }
    rows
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

#[allow(clippy::too_many_arguments)]
fn needs_you_sidebar_section(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    home: &crate::project_home::ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    scroll_handle: &gpui::ScrollHandle,
    scroll_index: usize,
    parent_focus: &gpui::FocusHandle,
    parent_scroll_index: usize,
    traversal: &SidebarKeyboardTraversal,
) -> Vec<AnyElement> {
    use crate::project_home::ProjectHomeSection;

    let mut rows = Vec::new();
    match &home.needs_you {
        ProjectHomeSection::Loading => {
            rows.push(sidebar_tree_status("Loading Needs you…", theme).into_any_element());
        }
        ProjectHomeSection::Failed(_) => {
            rows.push(sidebar_tree_status("Needs you unavailable", theme).into_any_element());
        }
        ProjectHomeSection::Ready(needs_you) if needs_you.rows.is_empty() => {}
        ProjectHomeSection::Ready(needs_you) => {
            let exact_count = needs_you.next.is_none().then_some(needs_you.rows.len());
            rows.push(
                sidebar_tree_group_heading("Needs you", exact_count, theme).into_any_element(),
            );
            for (index, row) in needs_you.rows.iter().take(5).enumerate() {
                let row_scroll_index = scroll_index + rows.len();
                let focus = window
                    .use_keyed_state(
                        format!("sidebar-needs-you-focus-{}", row.decision.request.id),
                        cx,
                        |_, cx| cx.focus_handle(),
                    )
                    .read(cx)
                    .clone();
                let position = traversal.register(
                    focus.clone(),
                    row_scroll_index,
                    format!("needs-you:{}", row.decision.request.id),
                );
                rows.push(
                    needs_you_sidebar_row(
                        window,
                        cx,
                        index,
                        row,
                        theme,
                        shell,
                        (scroll_handle, row_scroll_index),
                        parent_focus,
                        parent_scroll_index,
                        traversal,
                        position,
                    )
                    .into_any_element(),
                );
            }
            if needs_you.rows.len() > 5 || needs_you.next.is_some() {
                let show_all_index = scroll_index + rows.len();
                let show_all_focus = window
                    .use_keyed_state("sidebar-needs-you-show-all-focus", cx, |_, cx| {
                        cx.focus_handle()
                    })
                    .read(cx)
                    .clone();
                let show_all_position = traversal.register(
                    show_all_focus.clone(),
                    show_all_index,
                    "needs-you-show-all",
                );
                rows.push(sidebar_keyboard::traversal_wrapper(
                    crate::hull_row::HullRow::new("sidebar-needs-you-show-all-row", theme)
                        .w_full()
                        .h(px(SEAT_ROW_HEIGHT))
                        .track_focus(&show_all_focus)
                        .focusable()
                        .keyboard_focused(show_all_focus.is_focused(window))
                        .child(needs_you_show_all_button(
                            needs_you.rows.len(),
                            needs_you.next.is_some(),
                            theme,
                            shell,
                        )),
                    show_all_position,
                    scroll_handle,
                    traversal,
                    parent_focus,
                    parent_scroll_index,
                    shell,
                ));
            }
        }
    }
    rows
}

#[allow(clippy::too_many_arguments)]
fn needs_you_sidebar_row(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    index: usize,
    row: &crate::project_home::NeedsYouRow,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    scroll: (&gpui::ScrollHandle, usize),
    parent_focus: &gpui::FocusHandle,
    parent_scroll_index: usize,
    traversal: &SidebarKeyboardTraversal,
    position: usize,
) -> impl IntoElement {
    let decision = row.decision.request.id;
    let title = row.decision.request.question.clone();
    let weak = shell.clone();
    let weak_keyboard = shell.clone();
    let focus = window
        .use_keyed_state(
            format!("sidebar-needs-you-focus-{decision}"),
            cx,
            |_, cx| cx.focus_handle(),
        )
        .read(cx)
        .clone();
    let parent_focus = (*parent_focus).clone();
    let traversal = traversal.clone();
    let (scroll_handle, _) = scroll;
    let scroll_handle = scroll_handle.clone();
    div()
        .w_full()
        .on_key_down(move |event, window, cx| {
            if event.is_held {
                return;
            }
            match event.keystroke.key.as_str() {
                "up" => {
                    if !traversal.move_to(position, false, window, cx, &scroll_handle) {
                        parent_focus.focus(window, cx);
                        scroll_handle.scroll_to_item(parent_scroll_index);
                    }
                }
                "left" => {
                    parent_focus.focus(window, cx);
                    scroll_handle.scroll_to_item(parent_scroll_index);
                }
                "down" => {
                    if !traversal.move_to(position, true, window, cx, &scroll_handle) {
                        window.focus_next(cx);
                    }
                }
                "enter" | "return" => {
                    let _ = weak_keyboard.update(cx, |shell, cx| {
                        shell.open_inbox_decision(decision, window, cx);
                        if let Some(trigger_focus) = shell.project_overlay_return_focus.take() {
                            shell.project_overlay_open = false;
                            trigger_focus.focus(window, cx);
                            cx.notify();
                        }
                    });
                }
                _ => return,
            }
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(
            crate::hull_row::HullRow::new(("sidebar-needs-you-row", index), theme)
                .track_focus(&focus)
                .focusable()
                .rounded(px(CONTROL_RADIUS))
                .w_full()
                .h(px(SEAT_ROW_HEIGHT))
                .child(
                    Button::new(("sidebar-needs-you", index))
                        .ghost()
                        .tab_stop(false)
                        .w_full()
                        .min_w_0()
                        .px(px(36.))
                        .justify_start()
                        .text_size(px(META_SIZE))
                        .truncate()
                        .child(div().flex_1().min_w_0().truncate().text_left().child(title))
                        .on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                shell.open_inbox_decision(decision, window, cx);
                                if let Some(trigger_focus) =
                                    shell.project_overlay_return_focus.take()
                                {
                                    shell.project_overlay_open = false;
                                    trigger_focus.focus(window, cx);
                                    cx.notify();
                                }
                            });
                        }),
                ),
        )
        .into_any_element()
}

fn needs_you_show_all_button(
    row_count: usize,
    has_more: bool,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> Button {
    let label = if has_more {
        "Show all".to_owned()
    } else {
        format!("Show all {row_count}")
    };
    let weak = shell.clone();
    Button::new("sidebar-needs-you-show-all")
        .ghost()
        .tab_stop(false)
        .w_full()
        .h(px(SEAT_ROW_HEIGHT))
        .min_w_0()
        .px(px(36.))
        .justify_start()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .accessibility_label(label.clone())
        .child(div().flex_1().min_w_0().truncate().text_left().child(label))
        .on_click(move |_, window, cx| {
            let _ = weak.update(cx, |shell, cx| {
                shell.show_project_home(cx);
                shell.project_overlay_open = false;
                if let Some(trigger_focus) = shell.project_overlay_return_focus.take() {
                    trigger_focus.focus(window, cx);
                }
                cx.notify();
            });
        })
}

#[allow(clippy::too_many_arguments)]
#[allow(
    clippy::too_many_lines,
    reason = "Keeps each mission and its slices together in keyboard traversal order."
)]
fn mission_sidebar_section(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    home: &crate::project_home::ProjectHomeModel,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
    scroll_handle: &gpui::ScrollHandle,
    scroll_start: usize,
    parent_focus: &gpui::FocusHandle,
    parent_scroll_index: usize,
    traversal: &SidebarKeyboardTraversal,
) -> Vec<AnyElement> {
    use crate::project_home::ProjectHomeSection;

    let mut rows = Vec::new();
    match &home.mission_tree {
        ProjectHomeSection::Loading => {
            rows.push(sidebar_tree_status("Loading missions…", theme).into_any_element());
        }
        ProjectHomeSection::Failed(_) => {
            rows.push(sidebar_tree_status("Missions unavailable", theme).into_any_element());
        }
        ProjectHomeSection::Ready(snapshot) if !snapshot.missions.is_empty() => {
            rows.push(
                sidebar_tree_group_heading("Missions", Some(snapshot.missions.len()), theme)
                    .into_any_element(),
            );
            for mission in &snapshot.missions {
                let mission_element_id = format!("sidebar-mission-focus-{}", mission.id);
                let mission_focus = window
                    .use_keyed_state(mission_element_id.clone(), cx, |_, cx| cx.focus_handle())
                    .read(cx)
                    .clone();
                let first_slice_focus = mission.slices.first().map(|slice| {
                    window
                        .use_keyed_state(
                            format!("sidebar-slice-focus-{}", slice.id),
                            cx,
                            |_, cx| cx.focus_handle(),
                        )
                        .read(cx)
                        .clone()
                });
                let mission_selected = matches!(
                    selection.destination,
                    super::AppDestination::ProjectScope(scope)
                        if scope.mission() == Some(mission.id) && scope.slice().is_none()
                );
                let mission_index = scroll_start + rows.len();
                let mission_position = traversal.register(
                    mission_focus.clone(),
                    mission_index,
                    format!("mission:{}", mission.id),
                );
                rows.push(
                    mission_sidebar_row(
                        home.project,
                        mission.id,
                        &mission.name,
                        mission.needs_you_count,
                        !mission.slices.is_empty(),
                        mission_selected,
                        &mission_focus,
                        first_slice_focus,
                        theme,
                        shell,
                        scroll_handle,
                        parent_focus,
                        parent_scroll_index,
                        traversal,
                        mission_position,
                    )
                    .into_any_element(),
                );
                for slice in &mission.slices {
                    let slice_focus = window
                        .use_keyed_state(
                            format!("sidebar-slice-focus-{}", slice.id),
                            cx,
                            |_, cx| cx.focus_handle(),
                        )
                        .read(cx)
                        .clone();
                    let slice_selected = matches!(
                        selection.destination,
                        super::AppDestination::ProjectScope(scope)
                            if scope.mission() == Some(mission.id)
                                && scope.slice() == Some(slice.id)
                    );
                    let slice_index = scroll_start + rows.len();
                    let slice_position = traversal.register(
                        slice_focus.clone(),
                        slice_index,
                        format!("slice:{}", slice.id),
                    );
                    rows.push(
                        slice_sidebar_row(
                            home.project,
                            mission.id,
                            slice.id,
                            &slice.name,
                            slice.needs_you_count,
                            slice_selected,
                            &slice_focus,
                            mission_focus.clone(),
                            theme,
                            shell,
                            scroll_handle,
                            parent_focus,
                            parent_scroll_index,
                            traversal,
                            slice_position,
                        )
                        .into_any_element(),
                    );
                }
            }
        }
        ProjectHomeSection::Ready(_) => {}
    }
    rows
}

#[allow(clippy::too_many_arguments)]
fn mission_sidebar_row(
    project: ProjectId,
    mission: hull_core::MissionId,
    name: &str,
    needs_you_count: u64,
    has_slices: bool,
    selected: bool,
    focus: &gpui::FocusHandle,
    first_slice_focus: Option<gpui::FocusHandle>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    scroll_handle: &gpui::ScrollHandle,
    parent_focus: &gpui::FocusHandle,
    parent_scroll_index: usize,
    traversal: &SidebarKeyboardTraversal,
    position: usize,
) -> impl IntoElement {
    let scope = hull_core::Scope::new(project, Some(mission), None).ok();
    let weak = shell.clone();
    let weak_keyboard = shell.clone();
    let row_scroll_handle = scroll_handle.clone();
    let project_parent_focus = (*parent_focus).clone();
    let traversal = (*traversal).clone();
    let button_focus = (*focus).clone();
    let button = Button::new(format!("sidebar-mission-{mission}"))
        .ghost()
        .tab_stop(false)
        .selected(selected)
        .w_full()
        .h(px(SEAT_ROW_HEIGHT))
        .min_w_0()
        .pl(px(36.))
        .pr(px(12.))
        .justify_start()
        .text_size(px(META_SIZE))
        .text_color(theme.text)
        .accessibility_label(format!("Mission {name}"))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(div().min_w_0().truncate().child(name.to_owned()))
                .when(needs_you_count > 0, |this| {
                    this.child(sidebar_tree_count(needs_you_count, theme))
                }),
        )
        .when_some(scope, |button, scope| {
            button.on_click(move |_, window, cx| {
                button_focus.focus(window, cx);
                let _ = weak.update(cx, |shell, cx| shell.open_project_scope(scope, cx));
            })
        });
    div()
        .track_focus(focus)
        .tab_stop(true)
        .w_full()
        .focus_visible(|style| style.shadow(vec![crate::hull_row::keyboard_focus_ring(theme)]))
        .on_key_down(move |event, window, cx| {
            if event.is_held {
                return;
            }
            match event.keystroke.key.as_str() {
                "up" => {
                    if !traversal.move_to(position, false, window, cx, &row_scroll_handle) {
                        project_parent_focus.focus(window, cx);
                        row_scroll_handle.scroll_to_item(parent_scroll_index);
                    }
                }
                "down" => {
                    if !traversal.move_to(position, true, window, cx, &row_scroll_handle) {
                        window.focus_next(cx);
                    }
                }
                "left" => {
                    project_parent_focus.focus(window, cx);
                    row_scroll_handle.scroll_to_item(parent_scroll_index);
                }
                "right" if has_slices => {
                    if let Some(first_slice_focus) = &first_slice_focus {
                        first_slice_focus.focus(window, cx);
                    }
                }
                "enter" | "return" => {
                    if let Ok(scope) = hull_core::Scope::new(project, Some(mission), None) {
                        let _ = weak_keyboard
                            .update(cx, |shell, cx| shell.open_project_scope(scope, cx));
                    }
                }
                _ => return,
            }
            if matches!(event.keystroke.key.as_str(), "up" | "down" | "left") {
                let _ = weak_keyboard.update(cx, AppShell::clear_keyboard_navigation);
            }
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(button)
}

#[allow(clippy::too_many_arguments)]
fn slice_sidebar_row(
    project: ProjectId,
    mission: hull_core::MissionId,
    slice: hull_core::SliceId,
    name: &str,
    needs_you_count: u64,
    selected: bool,
    focus: &gpui::FocusHandle,
    parent_focus: gpui::FocusHandle,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    scroll_handle: &gpui::ScrollHandle,
    project_parent_focus: &gpui::FocusHandle,
    parent_scroll_index: usize,
    traversal: &SidebarKeyboardTraversal,
    position: usize,
) -> impl IntoElement {
    let scope = hull_core::Scope::new(project, Some(mission), Some(slice)).ok();
    let weak = shell.clone();
    let weak_keyboard = shell.clone();
    let row_scroll_handle = scroll_handle.clone();
    let traversal = (*traversal).clone();
    let project_parent_focus = project_parent_focus.clone();
    let button_focus = (*focus).clone();
    let button = Button::new(format!("sidebar-slice-{slice}"))
        .ghost()
        .tab_stop(false)
        .selected(selected)
        .w_full()
        .h(px(SEAT_ROW_HEIGHT - 2.))
        .min_w_0()
        .pl(px(52.))
        .pr(px(12.))
        .justify_start()
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_muted)
        .accessibility_label(format!("Slice {name}"))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(div().min_w_0().truncate().child(name.to_owned()))
                .when(needs_you_count > 0, |this| {
                    this.child(sidebar_tree_count(needs_you_count, theme))
                }),
        )
        .when_some(scope, |button, scope| {
            button.on_click(move |_, window, cx| {
                button_focus.focus(window, cx);
                let _ = weak.update(cx, |shell, cx| shell.open_project_scope(scope, cx));
            })
        });
    div()
        .track_focus(focus)
        .tab_stop(true)
        .w_full()
        .focus_visible(|style| style.shadow(vec![crate::hull_row::keyboard_focus_ring(theme)]))
        .on_key_down(move |event, window, cx| {
            if event.is_held {
                return;
            }
            match event.keystroke.key.as_str() {
                "up" => {
                    if !traversal.move_to(position, false, window, cx, &row_scroll_handle) {
                        project_parent_focus.focus(window, cx);
                        row_scroll_handle.scroll_to_item(parent_scroll_index);
                    }
                }
                "down" => {
                    if !traversal.move_to(position, true, window, cx, &row_scroll_handle) {
                        window.focus_next(cx);
                    }
                }
                "left" => parent_focus.focus(window, cx),
                "enter" | "return" => {
                    if let Ok(scope) = hull_core::Scope::new(project, Some(mission), Some(slice)) {
                        let _ = weak_keyboard
                            .update(cx, |shell, cx| shell.open_project_scope(scope, cx));
                    }
                }
                _ => return,
            }
            if matches!(event.keystroke.key.as_str(), "up" | "down" | "left") {
                let _ = weak_keyboard.update(cx, AppShell::clear_keyboard_navigation);
            }
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(button)
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn seats_sidebar_section(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    home: &crate::project_home::ProjectHomeModel,
    seats: &[AppSeat],
    sidebar_width: f32,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
    traversal: &SidebarKeyboardTraversal,
    scroll_start: usize,
) -> Vec<AnyElement> {
    use crate::project_home::ProjectHomeSection;

    let all_seats = seats.iter().cloned().enumerate().collect::<Vec<_>>();
    let (seats_header, seats_open, seats_focus) = roster_group_row(
        window,
        cx,
        format!("{}/seats", home.project),
        "Seats",
        seat_question_count(home, &all_seats),
        1,
        true,
        theme,
        shell,
        &selection.project_tree_focus,
        traversal,
        scroll_start,
    );
    let mut rows = vec![seats_header];
    if !seats_open {
        return rows;
    }
    match (&home.pods, &home.seats) {
        (_, ProjectHomeSection::Failed(_)) => {
            rows.push(super::sidebar_rows::seats_retry_row(theme, shell));
        }
        (ProjectHomeSection::Loading, _) | (_, ProjectHomeSection::Loading) => {
            rows.push(sidebar_tree_status("Loading seats…", theme).into_any_element());
        }
        (ProjectHomeSection::Failed(_), ProjectHomeSection::Ready(_)) => {
            let flat_seats = seats.iter().cloned().enumerate().collect::<Vec<_>>();
            register_sidebar_seat_targets(
                window,
                cx,
                &flat_seats,
                traversal,
                scroll_start + rows.len(),
                &seats_focus,
            );
            rows.extend(sidebar_seat_roster(
                window,
                cx,
                &flat_seats,
                sidebar_width,
                theme,
                selection,
                shell,
            ));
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
                    let count = seat_question_count(home, &grouped);
                    let selected = grouped
                        .iter()
                        .any(|(index, _)| selection.selected_index == Some(*index));
                    let (heading, open, focus) = roster_group_row(
                        window,
                        cx,
                        format!("{}/pod/{}", home.project, pod.id),
                        &pod.name,
                        count,
                        2,
                        selected || count.is_some_and(|count| count > 0),
                        theme,
                        shell,
                        &seats_focus,
                        traversal,
                        scroll_start + rows.len(),
                    );
                    rows.push(heading);
                    if !open {
                        continue;
                    }
                    register_sidebar_seat_targets(
                        window,
                        cx,
                        &grouped,
                        traversal,
                        scroll_start + rows.len(),
                        &focus,
                    );
                    rows.extend(sidebar_seat_roster(
                        window,
                        cx,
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
                    let count = seat_question_count(home, &ungrouped);
                    let selected = ungrouped
                        .iter()
                        .any(|(index, _)| selection.selected_index == Some(*index));
                    let (heading, open, focus) = roster_group_row(
                        window,
                        cx,
                        format!("{}/ungrouped", home.project),
                        "Ungrouped",
                        count,
                        2,
                        selected || count.is_some_and(|count| count > 0),
                        theme,
                        shell,
                        &seats_focus,
                        traversal,
                        scroll_start + rows.len(),
                    );
                    rows.push(heading);
                    if !open {
                        return rows;
                    }
                    register_sidebar_seat_targets(
                        window,
                        cx,
                        &ungrouped,
                        traversal,
                        scroll_start + rows.len(),
                        &focus,
                    );
                    rows.extend(sidebar_seat_roster(
                        window,
                        cx,
                        &ungrouped,
                        sidebar_width,
                        theme,
                        selection,
                        shell,
                    ));
                }
            } else if !seats.is_empty() {
                let flat_seats = seats.iter().cloned().enumerate().collect::<Vec<_>>();
                register_sidebar_seat_targets(
                    window,
                    cx,
                    &flat_seats,
                    traversal,
                    scroll_start + rows.len(),
                    &seats_focus,
                );
                rows.extend(sidebar_seat_roster(
                    window,
                    cx,
                    &flat_seats,
                    sidebar_width,
                    theme,
                    selection,
                    shell,
                ));
            }
        }
    }
    rows
}

#[allow(clippy::too_many_arguments)]
fn roster_group_row(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    key: String,
    label: &str,
    count: Option<usize>,
    depth: u16,
    default_open: bool,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    parent: &gpui::FocusHandle,
    traversal: &SidebarKeyboardTraversal,
    scroll_index: usize,
) -> (AnyElement, bool, gpui::FocusHandle) {
    let open = cx
        .global::<super::sidebar_tree_state::SidebarTreeState>()
        .is_open(&key, default_open);
    let focus = window
        .use_keyed_state(format!("sidebar-group-focus-{key}"), cx, |_, cx| {
            cx.focus_handle()
        })
        .read(cx)
        .clone();
    let position = traversal.register(focus.clone(), scroll_index, key.clone());
    traversal.set_parent(position, parent.clone());
    let row = super::sidebar_group_rows::render(
        super::sidebar_group_rows::GroupRow {
            key,
            label,
            count,
            depth,
            open,
            focus: &focus,
        },
        theme,
        shell,
    );
    (row, open, focus)
}

fn register_sidebar_seat_targets(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    seats: &[(usize, AppSeat)],
    traversal: &SidebarKeyboardTraversal,
    scroll_start: usize,
    parent: &gpui::FocusHandle,
) {
    for (position, (fixture_index, _)) in seats.iter().enumerate() {
        let focus = window
            .use_keyed_state(
                format!("sidebar-project-seat-focus-{fixture_index}"),
                cx,
                |_, cx| cx.focus_handle(),
            )
            .read(cx)
            .clone();
        let position = traversal.register(
            focus,
            scroll_start + position,
            format!("seat:{fixture_index}"),
        );
        traversal.set_parent(position, parent.clone());
    }
}

fn seat_question_count(
    home: &crate::project_home::ProjectHomeModel,
    seats: &[(usize, AppSeat)],
) -> Option<usize> {
    if !matches!(
        home.seats,
        crate::project_home::ProjectHomeSection::Ready(_)
    ) {
        return None;
    }
    let crate::project_home::ProjectHomeSection::Ready(questions) = &home.needs_you else {
        return None;
    };
    if questions.next.is_some() {
        return None;
    }
    Some(
        questions
            .rows
            .iter()
            .filter(|row| !home.snoozed.contains(&row.decision.request.id))
            .filter(|row| {
                let requester = row.decision.request.origin.requester.to_string();
                seats.iter().any(|(_, seat)| seat.id == requester)
            })
            .count(),
    )
}

fn sidebar_tree_group_heading(
    label: &str,
    count: Option<usize>,
    theme: &Theme,
) -> impl IntoElement {
    sidebar_tree_group_heading_at_depth(label, count, theme, 1)
}

fn sidebar_tree_group_heading_at_depth(
    label: &str,
    count: Option<usize>,
    theme: &Theme,
    depth: u16,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .h(px(24.))
        .mt(px(6.))
        .pl(px(crate::theme::SIDEBAR_TREE_LABEL_INSET
            + crate::theme::spacing::MD
                * f32::from(depth.saturating_sub(1))))
        .pr(px(12.))
        .items_center()
        .justify_between()
        .text_size(px(LABEL_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_faint)
        .child(label.to_owned())
        .when_some(count.filter(|count| *count > 0), |this, count| {
            this.child(sidebar_tree_count(count, theme))
        })
}

fn sidebar_tree_count(count: impl std::fmt::Display, theme: &Theme) -> impl IntoElement {
    div()
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_muted)
        .child(count.to_string())
}

fn sidebar_tree_status(message: &str, theme: &Theme) -> impl IntoElement {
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
