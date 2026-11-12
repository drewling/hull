use crate::view_model::app_seat_status_for_view;
use gpui::{
    AnyElement, Context, FocusHandle, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, WeakEntity, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::{Disableable, Icon, IconName, Sizable, h_flex};
use gpui_kit::TestSupportExt;
use hull_core::ProjectListItem;
use hull_core::SeatView;

use super::menu::{ProjectMenu, project_actions_button, project_actions_menu};
use super::rows::status_dot;
use super::{Active, SeatList, Sidebar, SidebarEvent, SidebarProps};
use crate::components::empty_state_note;
use crate::hull_row::HullRow;
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, ICON_SIZE, LABEL_SIZE, META_SIZE, PROJECT_LIST_ROW_HEIGHT,
    SEAT_ROW_HEIGHT, SIDEBAR_DETAIL_ROW_HEIGHT, SIDEBAR_GROUP_PAD_X, SIDEBAR_ROW_PAD_X,
    SIDEBAR_STATUS_GAP, spacing,
};
use crate::view_model::AppSeatStatus;

impl Sidebar {
    pub(super) fn project_list(
        &self,
        props: &SidebarProps,
        width: f32,
        ring: bool,
        weak: &WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let loading = self.loading || (props.screen_loading && !self.error);
        let mut rows = div().w_full().flex().flex_col().child(
            h_flex()
                .group("projects-header")
                .w_full()
                .h(px(24.))
                .mt(px(8.))
                .px(px(SIDEBAR_GROUP_PAD_X))
                .items_center()
                .justify_between()
                .text_size(px(LABEL_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_faint)
                .child("PROJECTS")
                .when(!loading, |header| {
                    let add = weak.clone();
                    header.child(
                        Button::new("new-project")
                            .icon(IconName::Plus)
                            .accessibility_label("Add project")
                            .tooltip("Add project")
                            .small()
                            .ghost()
                            .opacity(0.)
                            .group_hover("projects-header", |style| style.opacity(1.))
                            .focus(|style| style.opacity(1.))
                            .disabled(props.command_busy)
                            .on_click(move |_, _, cx| {
                                Self::send(&add, SidebarEvent::AddProject, cx);
                            }),
                    )
                }),
        );
        if self.projects.is_empty() {
            if loading {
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
            } else if self.error {
                rows = rows.child(self.retry_line(
                    "Could not load projects",
                    "retry-project-list",
                    weak,
                    cx,
                ));
            } else {
                rows = rows.child(status_line("No projects yet", cx));
            }
        }
        for project in &self.projects {
            rows = rows.child(self.project_row(project, props, width, weak, cx));
            if project.archived_at.is_none() && props.selected_project == Some(project.id) {
                rows = rows.child(project_tree(props, ring, weak, cx));
            }
        }
        if let Some(notice) = &props.notice {
            rows = rows.child(status_line(notice, cx));
        }
        if self.error && !self.projects.is_empty() {
            rows = rows.child(self.retry_line(
                "Could not load more projects",
                "retry-project-page",
                weak,
                cx,
            ));
        } else if self.next_offset.is_some() {
            let more = weak.clone();
            rows = rows.child(
                Button::new("load-more-projects")
                    .label(if loading {
                        "Loading more…"
                    } else {
                        "Load more projects"
                    })
                    .small()
                    .ghost()
                    .disabled(loading || props.command_busy)
                    .on_click(move |_, _, cx| {
                        // The view or window may already be closed.
                        more.update(cx, Self::load_more).ok();
                    }),
            );
        }
        if props.no_seats && !self.projects.is_empty() {
            rows = rows.child(
                div().px(px(16.)).child(
                    empty_state_note("No seats yet", cx)
                        .id("sidebar-no-seats")
                        .role(gpui::Role::Label)
                        .aria_label("No seats yet")
                        .test_support(),
                ),
            );
        }
        rows
    }

    fn retry_line(
        &self,
        message: &'static str,
        id: &'static str,
        weak: &WeakEntity<Self>,
        cx: &gpui::App,
    ) -> impl IntoElement {
        let retry = weak.clone();
        h_flex()
            .px(px(16.))
            .py(px(8.))
            .gap(px(8.))
            .text_size(px(META_SIZE))
            .text_color(cx.hull_theme().text_muted)
            .child(message)
            .child(
                Button::new(id)
                    .label("Retry")
                    .small()
                    .ghost()
                    .on_click(move |_, _, cx| {
                        // The view or window may already be closed.
                        retry.update(cx, Self::retry).ok();
                    }),
            )
    }

    fn project_row(
        &self,
        project: &ProjectListItem,
        props: &SidebarProps,
        width: f32,
        weak: &WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let id = project.id;
        let active = project.archived_at.is_none();
        let current = active && props.selected_project == Some(id);
        let selected = current && props.active == Active::Project;
        let label = accessibility_label(&project.name, props.root_issue.filter(|_| current));
        let group = format!("project-row-group-{id:?}");
        let select = weak.clone();
        let name = project.name.clone();
        let busy = props.command_busy;
        let menu = ProjectMenu {
            id,
            active,
            busy,
            open: self.menu_project == Some(id),
            selected,
        };
        let row = HullRow::new(format!("project-row-container-{id:?}"))
            .selected(selected)
            .group(group.clone())
            .w(px(width))
            .h(px(PROJECT_LIST_ROW_HEIGHT))
            .items_center()
            .child(
                Button::new(format!("project-row-{id:?}"))
                    .ghost()
                    .h(px(PROJECT_LIST_ROW_HEIGHT))
                    .flex_1()
                    .min_w_0()
                    .px(px(SIDEBAR_ROW_PAD_X))
                    .text_size(px(BODY_SIZE))
                    .justify_start()
                    .focus_visible(crate::theme::inset_focus_ring(cx))
                    .accessibility_label(label)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(SIDEBAR_STATUS_GAP))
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
                                    .font_weight(if current {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .child(project.name.clone())
                                    .when(!active, |name| name.text_color(theme.text_muted)),
                            )
                            .when_some(
                                props.needs_you.filter(|count| *count > 0 && current),
                                |row, count| {
                                    row.child(
                                        div()
                                            .text_size(px(LABEL_SIZE))
                                            .text_color(theme.text_muted)
                                            .child(count.to_string()),
                                    )
                                },
                            ),
                    )
                    .on_click(move |event, _, cx| {
                        let event = if event.click_count() == 2 {
                            SidebarEvent::RenameProject(id)
                        } else if active {
                            SidebarEvent::OpenProject {
                                id,
                                name: name.clone(),
                            }
                        } else {
                            return;
                        };
                        Self::send(&select, event, cx);
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .mr(px(spacing::XS))
                    .child(project_actions_button(menu, &group, weak, cx)),
            );
        let context = weak.clone();
        div()
            .id(format!("project-row-context-menu-{id:?}"))
            .w(px(width))
            .h(px(PROJECT_LIST_ROW_HEIGHT))
            .child(row)
            .context_menu(move |popup, _, _| project_actions_menu(popup, menu, &context))
            .into_any_element()
    }
}

fn project_tree(
    props: &SidebarProps,
    ring: bool,
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let mut tree = div().w_full().flex().flex_col();
    if let Some((message, _)) = props.root_issue {
        tree = tree.child(
            h_flex()
                .id("project-root-sidebar-status")
                .debug_selector(|| "project-root-sidebar-status".to_owned())
                .role(gpui::Role::Status)
                .w_full()
                .h(px(SEAT_ROW_HEIGHT))
                .pl(px(36.))
                .gap(px(SIDEBAR_STATUS_GAP))
                .items_center()
                .text_size(px(LABEL_SIZE))
                .text_color(theme.status_waiting)
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(12.))
                        .text_color(theme.status_waiting),
                )
                .child(div().min_w_0().truncate().child(message)),
        );
    }
    match &props.seats {
        SeatList::Loading => tree.child(tree_status("Loading seats…", cx)),
        SeatList::Unavailable => tree.child(tree_status("Seats unavailable", cx)),
        SeatList::Ready(seats) => {
            tree.child(div().w_full().flex().flex_col().gap(px(2.)).children(
                seats.iter().enumerate().map(|(index, seat)| {
                    let selected = props.selected_seat == Some(seat.seat);
                    let focused = ring && props.rail_index == index;
                    let handle = (focused && !props.overlay).then_some(&props.roster_focus);
                    seat_row(seat, selected, focused, handle, weak, cx)
                }),
            ))
        }
    }
}

fn seat_row(
    seat: &SeatView,
    selected: bool,
    keyboard_focused: bool,
    focus: Option<&FocusHandle>,
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let task = match &seat.current_task {
        Ok(Some(task)) => Some(task.title.trim()).filter(|title| !title.is_empty()),
        _ => None,
    };
    let (_, activity_detail) =
        crate::view_model::format_last_activity(seat.last_activity, hull_core::Timestamp::now());
    let mut label = vec![seat.display_name.as_str()];
    label.extend(task);
    label.extend([
        app_seat_status_for_view(seat).label(),
        activity_detail.as_str(),
    ]);
    let label = label.join(", ");
    let open = weak.clone();
    let seat_id = seat.seat;
    let mut row = HullRow::new(format!("seat-row-{seat_id}"))
        .selected(selected)
        .keyboard_focused(keyboard_focused)
        .accessibility_label(label.clone())
        .tooltip(label)
        .h(px(SIDEBAR_DETAIL_ROW_HEIGHT))
        .pl(px(spacing::MD * 3.0))
        .pr(px(spacing::XS))
        .py_0()
        .items_center()
        .text_size(px(BODY_SIZE))
        .child(
            h_flex()
                .id(format!("seat-label-{seat_id}"))
                .debug_selector(|| "sidebar-seat-label".to_owned())
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(
                    div()
                        .w(px(ICON_SIZE))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .when(
                            app_seat_status_for_view(seat) == AppSeatStatus::Running,
                            |slot| slot.child(status_dot(app_seat_status_for_view(seat), cx)),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .child(seat.display_name.clone()),
                )
                .when_some(task, |line, task| {
                    line.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(task.to_owned()),
                    )
                }),
        )
        .on_click(move |_, _, cx| Sidebar::send(&open, SidebarEvent::OpenSeat(seat_id), cx));
    if let Some(focus) = focus {
        row = row.track_focus(focus);
    }
    row
}

fn tree_status(message: &str, cx: &gpui::App) -> impl IntoElement {
    div()
        .w_full()
        .h(px(SEAT_ROW_HEIGHT))
        .pl(px(36.))
        .flex()
        .items_center()
        .text_size(px(LABEL_SIZE))
        .text_color(cx.hull_theme().text_muted)
        .child(message.to_owned())
}

fn status_line(text: &str, cx: &gpui::App) -> impl IntoElement {
    div()
        .id(format!("sidebar-status-{text}"))
        .role(gpui::Role::Label)
        .aria_label(text.to_owned())
        .px(px(crate::theme::SIDEBAR_HEADER_INSET_X))
        .py(px(8.))
        .text_size(px(META_SIZE))
        .text_color(cx.hull_theme().text_muted)
        .child(text.to_owned())
        .test_support()
}

fn accessibility_label(name: &str, root_issue: Option<(&str, &str)>) -> String {
    match root_issue {
        Some((message, guidance)) => format!("Project {name}. {message}. {guidance}"),
        None => format!("Project {name}"),
    }
}
