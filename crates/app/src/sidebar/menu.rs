use gpui::{
    Anchor, AnyElement, Context, DismissEvent, Focusable as _, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Styled, WeakEntity, div, prelude::*, px, svg,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_component::{Disableable, Icon, IconName, Selectable, Sizable, h_flex, popover::Popover};

mod switcher;
use hull_core::ProjectId;
pub(super) use switcher::SwitcherMenu;
use switcher::{AddState, ProjectStatus, SwitcherData};
pub(crate) use switcher::{OpenSwitcher, bindings as switcher_bindings};

use super::{Sidebar, SidebarEvent, SidebarProps};
use crate::sidebar::SIDEBAR_RAIL_WIDTH;
use crate::theme::{ActiveHullTheme as _, CONTROL_RADIUS, spacing};

const SIDEBAR_HEADER_HEIGHT: f32 = 28.0;
const SIDEBAR_HEADER_GAP: f32 = 8.0;
const SIDEBAR_COMPACT_SWITCHER_WIDTH: f32 = 45.0;
const SIDEBAR_MARK_BOX_SIZE: f32 = 20.0;
const SIDEBAR_MARK_GLYPH_SIZE: f32 = 12.0;
const SIDEBAR_WORDMARK_SIZE: f32 = 13.0;
const PROJECT_MENU_ACTION_ROW_HEIGHT: f32 = 29.0;
const PROJECT_MENU_DIVIDER_TOP_PADDING: f32 = 2.0;
const PROJECT_MENU_CONTENT_PADDING: f32 = 8.0;

impl Sidebar {
    pub(super) fn switcher(
        &self,
        props: &SidebarProps,
        width: f32,
        focused: bool,
        return_focus: &gpui::FocusHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let menu_open = self.switcher_open;
        let projects = self
            .projects
            .iter()
            .filter(|project| project.archived_at.is_none())
            .map(|project| (project.id, project.name.clone()))
            .collect::<Vec<_>>();
        let button = switcher_button(props, width, self.switcher_open, focused, cx);
        let weak = cx.weak_entity();
        let data = SwitcherData {
            projects,
            selected: props.selected_project,
            status: if self.loading_offset.is_some_and(|offset| offset > 0) {
                ProjectStatus::LoadingMore
            } else if self.loading || self.refreshing || self.data.is_none() {
                ProjectStatus::Loading
            } else if self.error {
                ProjectStatus::Failed(if self.failed_offset.is_some_and(|offset| offset > 0) {
                    "Couldn't load more projects"
                } else if !self.projects.is_empty() {
                    "Couldn't refresh projects"
                } else {
                    "Couldn't load projects"
                })
            } else {
                ProjectStatus::Ready
            },
            has_more: self.next_offset.is_some(),
            add: if props.command_busy {
                AddState::Busy
            } else {
                AddState::Ready
            },
            appearance: props.appearance,
            contrast: props.increase_contrast,
        };
        let menu_sidebar = weak.clone();
        let return_focus = return_focus.clone();
        let content_menu = self.switcher_menu.clone();
        let open_menu = self.switcher_menu.clone();
        Popover::new("hull-project-switcher-popover")
            .appearance(false)
            .overlay_closable(false)
            .trigger(button)
            .anchor(Anchor::TopLeft)
            .open(menu_open)
            .content(move |_, window, cx| {
                if let Some(menu) = content_menu.borrow().clone() {
                    menu.update(cx, |menu, cx| menu.update_data(data.clone(), cx));
                    return menu;
                }
                let menu = cx.new(|cx| {
                    SwitcherMenu::new(data.clone(), menu_sidebar.clone(), return_focus.clone(), cx)
                });
                let focus_menu = menu.clone();
                window
                    .on_next_frame(move |window, cx| focus_menu.focus_handle(cx).focus(window, cx));
                let popover = cx.entity().downgrade();
                window
                    .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                        if let Some(popover) = popover.upgrade() {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                        }
                    })
                    .detach();
                *content_menu.borrow_mut() = Some(menu.clone());
                menu
            })
            .on_open_change(move |open, _, cx| {
                let open = *open;
                if !open {
                    *open_menu.borrow_mut() = None;
                }
                // The view or window may already be closed.
                drop(weak.update(cx, |sidebar, cx| sidebar.set_switcher_open(open, cx)));
            })
            .into_any_element()
    }
}

/// What one project row's actions menu needs to draw and to act.
#[derive(Clone, Copy)]
pub(super) struct ProjectMenu {
    pub(super) id: ProjectId,
    pub(super) active: bool,
    pub(super) busy: bool,
    pub(super) open: bool,
    pub(super) selected: bool,
}

pub(super) fn project_actions_button(
    menu: ProjectMenu,
    row_group: &str,
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let ProjectMenu {
        id,
        busy,
        open,
        selected,
        ..
    } = menu;
    let (menu_weak, open_weak) = (weak.clone(), weak.clone());
    Button::new(format!("project-menu-{id:?}"))
        .flex_none()
        .accessibility_label("Project actions")
        .tooltip("Project actions")
        .small()
        .ghost()
        .rounded(px(CONTROL_RADIUS))
        .child(if busy {
            crate::hull_spinner::hull_spinner(
                crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                true,
                cx,
            )
            .into_any_element()
        } else {
            Icon::new(IconName::Ellipsis).into_any_element()
        })
        .disabled(busy)
        .selected(open)
        .group_hover(row_group.to_owned(), |style| style.opacity(1.))
        .focus(|style| style.opacity(1.))
        .opacity(if open || selected { 1. } else { 0. })
        .dropdown_menu_with_anchor(Anchor::TopRight, move |popup, _, _| {
            project_actions_menu(popup, menu, &menu_weak)
        })
        .on_open_change(move |open, _, cx| {
            let open = *open;
            // The view or window may already be closed.
            open_weak
                .update(cx, |sidebar, cx| {
                    sidebar.menu_project = open.then_some(id);
                    cx.notify();
                })
                .ok();
        })
}

pub(super) fn project_actions_menu(
    popup: PopupMenu,
    menu: ProjectMenu,
    weak: &WeakEntity<Sidebar>,
) -> PopupMenu {
    let ProjectMenu {
        id, active, busy, ..
    } = menu;
    let item = |label: &'static str, event: fn(ProjectId, bool) -> SidebarEvent| {
        let weak = weak.clone();
        PopupMenuItem::new(label)
            .disabled(busy)
            .on_click(move |_, _, cx| {
                // The view or window may already be closed.
                weak.update(cx, |sidebar, cx| {
                    sidebar.menu_project = None;
                    cx.emit(event(id, active));
                })
                .ok();
            })
    };
    // The toolkit separator is 2px; the design uses a 1px line above the last action.
    let archive_label = if active { "Archive" } else { "Restore" };
    let archive_weak = weak.clone();
    let archive = PopupMenuItem::element(move |_, cx| {
        h_flex()
            .w_full()
            .h(px(PROJECT_MENU_ACTION_ROW_HEIGHT))
            .mx(px(-PROJECT_MENU_CONTENT_PADDING))
            .pt(px(PROJECT_MENU_DIVIDER_TOP_PADDING))
            .pl(px(PROJECT_MENU_CONTENT_PADDING))
            .items_center()
            .border_t_1()
            .border_color(cx.hull_theme().border)
            .child(archive_label)
    })
    .disabled(busy)
    .on_click(move |_, _, cx| {
        // The view or window may already be closed.
        archive_weak
            .update(cx, |sidebar, cx| {
                sidebar.menu_project = None;
                cx.emit(SidebarEvent::ArchiveProject {
                    id,
                    archived: active,
                });
            })
            .ok();
    });
    popup
        .item(item("Routines", |id, _| SidebarEvent::OpenRoutines(id)).disabled(busy || !active))
        .item(item("Rename", |id, _| SidebarEvent::RenameProject(id)))
        .item(archive)
        .min_w(px(160.))
}

fn switcher_button(
    props: &SidebarProps,
    width: f32,
    menu_open: bool,
    focused: bool,
    cx: &gpui::App,
) -> Button {
    let theme = cx.hull_theme();
    let compact = width <= SIDEBAR_RAIL_WIDTH;
    let trigger_width = if compact {
        SIDEBAR_COMPACT_SWITCHER_WIDTH
    } else {
        width
    };
    let project_name = props.project_name.clone();
    Button::new("hull-project-switcher")
        .ghost()
        .w(px(trigger_width))
        .h(px(SIDEBAR_HEADER_HEIGHT))
        .pl(px(spacing::XXS))
        .pr(px(spacing::XS))
        .when(compact, |this| this.justify_center())
        .rounded(px(CONTROL_RADIUS))
        .justify_start()
        .when(focused, |this| this.border_1().border_color(theme.focus))
        .when(menu_open || (compact && props.switcher_active), |this| {
            this.bg(theme.selected)
        })
        .when(compact, |this| this.tooltip("Project switcher"))
        .focus(|style| style.border_1().border_color(theme.focus))
        .accessibility_label(format!(
            "Project switcher, {project_name}. Press Command-Shift-O to open."
        ))
        .child(switcher_contents(props, compact, cx))
}

fn switcher_contents(props: &SidebarProps, compact: bool, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.hull_theme();
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .when(compact, gpui::Styled::justify_center)
        .gap(px(SIDEBAR_HEADER_GAP))
        .child(
            div()
                .size(px(SIDEBAR_MARK_BOX_SIZE))
                .rounded(px(CONTROL_RADIUS))
                .when(!compact, |tile| tile.bg(theme.raised))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .data(include_bytes!(
                            "../../../../assets/icon/Hull.icon/Assets/icon.svg"
                        ))
                        .size(px(SIDEBAR_MARK_GLYPH_SIZE))
                        .text_color(theme.text_muted),
                ),
        )
        .when(compact, |this| {
            this.child(
                Icon::new(IconName::ChevronsUpDown)
                    .size(px(12.))
                    .text_color(theme.text_faint),
            )
        })
        .when(!compact, |this| {
            this.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(SIDEBAR_WORDMARK_SIZE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(props.project_name.clone()),
            )
            .child(
                Icon::new(IconName::ChevronsUpDown)
                    .size(px(12.))
                    .text_color(theme.text_faint),
            )
        })
}
