#[allow(clippy::wildcard_imports)]
use super::*;
use gpui_component::Selectable;
use gpui_component::menu::ContextMenuExt as _;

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

fn needs_you_sidebar_section(
    home: &crate::project_home::ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    collapse_for_project_home: bool,
) -> impl IntoElement {
    use crate::project_home::ProjectHomeSection;

    let mut section = div().w_full().flex().flex_col();
    match &home.needs_you {
        ProjectHomeSection::Loading => {
            section = section.child(sidebar_tree_status("Loading Needs you…", theme));
        }
        ProjectHomeSection::Failed(_) => {
            section = section.child(sidebar_tree_status("Needs you unavailable", theme));
        }
        ProjectHomeSection::Ready(needs_you) if needs_you.rows.is_empty() => {}
        ProjectHomeSection::Ready(needs_you) => {
            let visible_rows = home.visible_needs_you_rows().unwrap_or_default();
            if visible_rows.is_empty() && needs_you.next.is_none() {
                return section;
            }
            if collapse_for_project_home {
                let expanded = home.sidebar_needs_you_expanded;
                let weak = shell.clone();
                section = section.child(
                    Button::new("sidebar-needs-you-toggle")
                        .ghost()
                        .rounded_none()
                        .w_full()
                        .h(px(crate::theme::SIDEBAR_GROUP_HEADING_HEIGHT))
                        .mt(px(crate::theme::SIDEBAR_GROUP_HEADING_MARGIN_TOP))
                        .pl(px(crate::theme::SIDEBAR_TREE_INDENT))
                        .pr(px(crate::theme::SIDEBAR_TREE_RIGHT_INSET))
                        .justify_between()
                        .text_size(px(LABEL_SIZE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_faint)
                        .accessibility_label(if expanded {
                            "Collapse Needs you questions"
                        } else {
                            "Expand Needs you questions"
                        })
                        .child("Needs you")
                        .child(
                            Icon::new(if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(px(crate::theme::SIDEBAR_DISCLOSURE_ICON_SIZE)),
                        )
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                if let Some(home) = shell.project_home.as_mut() {
                                    home.sidebar_needs_you_expanded =
                                        !home.sidebar_needs_you_expanded;
                                }
                                cx.notify();
                            });
                        }),
                );
                if expanded {
                    for (index, row) in visible_rows.iter().take(SIDEBAR_NEEDS_YOU_ROWS).enumerate()
                    {
                        section = section.child(needs_you_question_row(index, row, theme, shell));
                    }
                    if let Some(label) =
                        needs_you_more_label(visible_rows.len(), needs_you.next.is_some())
                    {
                        section =
                            section.child(needs_you_more_row(label, home.project, theme, shell));
                    }
                }
            } else {
                section = section.child(sidebar_tree_group_heading("Needs you", theme));
                for (index, row) in visible_rows.iter().take(SIDEBAR_NEEDS_YOU_ROWS).enumerate() {
                    section = section.child(needs_you_question_row(index, row, theme, shell));
                }
                if let Some(label) =
                    needs_you_more_label(visible_rows.len(), needs_you.next.is_some())
                {
                    section = section.child(needs_you_more_row(label, home.project, theme, shell));
                }
            }
        }
    }
    section
}

/// A question row reads like a seat row: 13px title, and a muted "{seat} asks" line when known.
fn needs_you_question_row(
    index: usize,
    row: &crate::project_home::NeedsYouRow,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let decision = row.decision.request.id;
    let project = row.decision.request.scope.project();
    let title = row.decision.request.question.clone();
    let age = crate::format::relative_age_since(row.decision.request.created_at);
    let asker = row
        .requester_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .map(|name| format!("{name} asks"));
    let accessibility = match &asker {
        Some(asker) => format!("{title}, {asker}, waiting {age}"),
        None => format!("{title}, waiting {age}"),
    };
    let weak = shell.clone();
    Button::new(("sidebar-needs-you", index))
        .ghost()
        .rounded_none()
        .w_full()
        .h(px(if asker.is_some() { 44. } else { 28. }))
        .min_w_0()
        .pl(px(spacing::XL + spacing::XS / 2.))
        .pr(px(spacing::XL + spacing::XS / 2.))
        .justify_start()
        .focus_visible(crate::theme::inset_focus_ring(theme))
        .accessibility_label(accessibility)
        .tooltip(title.clone())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(spacing::SM))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(BODY_SIZE))
                                .truncate()
                                .child(title),
                        )
                        .when(asker.is_none(), |this| {
                            this.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(META_SIZE))
                                    .text_color(theme.text_faint)
                                    .child(age.clone()),
                            )
                        }),
                )
                .children(asker.map(|asker| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(format!("{asker} \u{b7} {age}"))
                })),
        )
        .on_click(move |_, window, cx| {
            let _ = weak.update(cx, |shell, cx| {
                shell.open_inbox_decision(project, decision, window, cx);
            });
        })
}

fn needs_you_more_row(
    label: String,
    project: hull_core::ProjectId,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let weak = shell.clone();
    Button::new("sidebar-needs-you-more")
        .ghost()
        .rounded_none()
        .w_full()
        .h(px(SEAT_ROW_HEIGHT))
        .min_w_0()
        .pl(px(spacing::XL + spacing::XS / 2.))
        .pr(px(spacing::XL + spacing::XS / 2.))
        .justify_start()
        .focus_visible(crate::theme::inset_focus_ring(theme))
        .accessibility_label(label.clone())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .truncate()
                .child(label),
        )
        .on_click(move |_, window, cx| {
            let _ = weak.update(cx, |shell, cx| {
                shell.enter_project_inbox(project, window, cx);
            });
        })
}

const SIDEBAR_NEEDS_YOU_ROWS: usize = 5;

/// Label for the row that opens the project Inbox when the sidebar cannot list every question.
/// The count is exact only when no further page exists.
fn needs_you_more_label(visible: usize, has_next_page: bool) -> Option<String> {
    let hidden = visible.saturating_sub(SIDEBAR_NEEDS_YOU_ROWS);
    match (hidden, has_next_page) {
        (0, false) => None,
        (hidden, false) => Some(format!("{hidden} more in Inbox")),
        (_, true) => Some("More in Inbox".to_owned()),
    }
}

fn mission_sidebar_section(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    home: &crate::project_home::ProjectHomeModel,
    theme: &Theme,
    selection: &SidebarSelection,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    use crate::project_home::ProjectHomeSection;

    let mut section = div().w_full().flex().flex_col();
    match &home.mission_tree {
        ProjectHomeSection::Loading => {
            section = section.child(sidebar_tree_status("Loading missions…", theme));
        }
        ProjectHomeSection::Failed(_) => {
            section = section.child(sidebar_tree_status("Missions unavailable", theme));
        }
        ProjectHomeSection::Ready(snapshot) if !snapshot.missions.is_empty() => {
            section = section.child(sidebar_tree_group_heading("Missions", theme));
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
                section = section.child(mission_sidebar_row(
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
                ));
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
                    section = section.child(slice_sidebar_row(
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
                    ));
                }
            }
        }
        ProjectHomeSection::Ready(_) => {}
    }
    section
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
) -> impl IntoElement {
    let scope = hull_core::Scope::new(project, Some(mission), None).ok();
    let weak = shell.clone();
    let weak_keyboard = shell.clone();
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
        .on_key_down(move |event, window, cx| {
            if event.is_held {
                return;
            }
            match event.keystroke.key.as_str() {
                "up" => window.focus_prev(cx),
                "down" => window.focus_next(cx),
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
) -> impl IntoElement {
    let scope = hull_core::Scope::new(project, Some(mission), Some(slice)).ok();
    let weak = shell.clone();
    let weak_keyboard = shell.clone();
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
        .on_key_down(move |event, window, cx| {
            if event.is_held {
                return;
            }
            match event.keystroke.key.as_str() {
                "up" => window.focus_prev(cx),
                "down" => window.focus_next(cx),
                "left" => parent_focus.focus(window, cx),
                "enter" | "return" => {
                    if let Ok(scope) = hull_core::Scope::new(project, Some(mission), Some(slice)) {
                        let _ = weak_keyboard
                            .update(cx, |shell, cx| shell.open_project_scope(scope, cx));
                    }
                }
                _ => return,
            }
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(button)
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

fn sidebar_tree_group_heading(label: &str, theme: &Theme) -> impl IntoElement {
    h_flex()
        .w_full()
        .h(px(crate::theme::SIDEBAR_GROUP_HEADING_HEIGHT))
        .mt(px(crate::theme::SIDEBAR_GROUP_HEADING_MARGIN_TOP))
        .pl(px(crate::theme::SIDEBAR_TREE_INDENT))
        .pr(px(crate::theme::SIDEBAR_TREE_RIGHT_INSET))
        .items_center()
        .text_size(px(LABEL_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_faint)
        .child(label.to_owned())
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

#[cfg(test)]
mod needs_you_more_tests {
    use super::needs_you_more_label;

    #[test]
    fn more_row_counts_only_when_every_question_is_loaded() {
        assert_eq!(needs_you_more_label(5, false), None);
        assert_eq!(
            needs_you_more_label(8, false).as_deref(),
            Some("3 more in Inbox")
        );
        assert_eq!(
            needs_you_more_label(5, true).as_deref(),
            Some("More in Inbox")
        );
        assert_eq!(
            needs_you_more_label(2, true).as_deref(),
            Some("More in Inbox")
        );
    }
}
