use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, Context, DismissEvent, Focusable as _, FontWeight, InteractiveElement,
    IntoElement, Keystroke, ParentElement, Styled, WeakEntity, Window, WindowAppearance, div,
    prelude::*, px, svg,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_component::{
    Disableable, Icon, IconName, Selectable, Sizable, h_flex, popover::Popover, tooltip::Tooltip,
};
use hull_core::ProjectId;

use super::{Sidebar, SidebarEvent, SidebarProps};
use crate::sidebar::{SIDEBAR_HEADER_INSET_X, SIDEBAR_RAIL_WIDTH, SIDEBAR_WIDTH};
use crate::theme::{ActiveHullTheme as _, CONTROL_RADIUS};

const SIDEBAR_HEADER_HEIGHT: f32 = 28.0;
// The button's text side bearing contributes 1 px to the measured visual gap.
const SIDEBAR_HEADER_GAP: f32 = 7.0;
const SIDEBAR_MARK_BOX_SIZE: f32 = 20.0;
const SIDEBAR_MARK_GLYPH_SIZE: f32 = 12.0;
const SIDEBAR_WORDMARK_SIZE: f32 = 13.0;

impl Sidebar {
    pub(super) fn switcher(
        &self,
        props: &SidebarProps,
        width: f32,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let compact = width <= SIDEBAR_RAIL_WIDTH;
        let menu_open = self.switcher_open;
        let menu_width = if compact {
            (SIDEBAR_WIDTH - 16.0).min(360.0)
        } else {
            (width - 8.0).min(360.0)
        };
        let projects = self
            .projects
            .iter()
            .filter(|project| project.archived_at.is_none())
            .map(|project| (project.id, project.name.clone()))
            .collect::<Vec<_>>();
        let button = switcher_button(props, width, self.switcher_open, focused, cx);
        let weak = cx.weak_entity();
        let menu_builder = switcher_menu(projects, menu_width, props, &weak);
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
                    return menu;
                }
                let builder = menu_builder.clone();
                let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                    builder(menu, window, cx)
                });
                let focus_menu = menu.clone();
                window.on_next_frame(move |window, cx| {
                    let focus_handle = focus_menu.focus_handle(cx);
                    focus_handle.focus(window, cx);
                    // PopupMenu's first Down selects the non-interactive identity row.
                    // Advance twice so the open menu visibly highlights the first project.
                    if let Ok(down) = Keystroke::parse("down") {
                        window.dispatch_keystroke(down.clone(), cx);
                        window.dispatch_keystroke(down, cx);
                    }
                });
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
    popup
        .item(item("Routines", |id, _| SidebarEvent::OpenRoutines(id)).disabled(busy || !active))
        .item(item("Rename", |id, _| SidebarEvent::RenameProject(id)))
        .item(PopupMenuItem::separator())
        .item(item(
            if active { "Archive" } else { "Restore" },
            |id, active| SidebarEvent::ArchiveProject {
                id,
                archived: active,
            },
        ))
        .min_w(px(160.))
}

type MenuBuilder = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

fn switcher_menu(
    projects: Vec<(ProjectId, String)>,
    menu_width: f32,
    props: &SidebarProps,
    weak: &WeakEntity<Sidebar>,
) -> MenuBuilder {
    let selected_project = props.selected_project;
    let busy = props.command_busy;
    let (appearance, contrast) = (props.appearance, props.increase_contrast);
    let build_weak = weak.clone();
    Rc::new(
        move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
            let mut menu = menu
                .min_w(px(menu_width))
                .max_w(px(menu_width))
                .item(PopupMenuItem::new("Local").disabled(true))
                .separator()
                .label("Projects");
            for (id, name) in projects.iter().cloned() {
                let weak = build_weak.clone();
                let (display, tooltip) = (name.clone(), name.clone());
                let label_width = (menu_width - 64.0).max(0.0);
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        let tooltip = tooltip.clone();
                        h_flex().w_full().min_w_0().child(
                            div()
                                .id(format!("project-switcher-label-{id}"))
                                .flex_1()
                                .min_w_0()
                                .max_w(px(label_width))
                                .truncate()
                                .child(display.clone())
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tooltip.clone()).build(window, cx)
                                }),
                        )
                    })
                    .checked(selected_project == Some(id))
                    .on_click(move |_, _, cx| {
                        Sidebar::send(
                            &weak,
                            SidebarEvent::OpenProject {
                                id,
                                name: name.clone(),
                            },
                            cx,
                        );
                    }),
                );
            }
            let add = build_weak.clone();
            menu = menu
                .separator()
                .item(PopupMenuItem::new("Add project…").disabled(busy).on_click(
                    move |_, _, cx| {
                        Sidebar::send(&add, SidebarEvent::AddProject, cx);
                    },
                ))
                .separator();
            let appearance_weak = build_weak.clone();
            menu = menu.submenu("Appearance", window, cx, move |menu, _, _| {
                let choices = [
                    ("System", None),
                    ("Light", Some(WindowAppearance::Light)),
                    ("Dark", Some(WindowAppearance::Dark)),
                ];
                let mut menu = menu;
                for (label, choice) in choices {
                    let weak = appearance_weak.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(appearance == choice)
                            .on_click(move |_, _, cx| {
                                Sidebar::send(&weak, SidebarEvent::SetAppearance(choice), cx);
                            }),
                    );
                }
                let weak = appearance_weak.clone();
                menu.separator().item(
                    PopupMenuItem::new("Increase contrast")
                        .checked(contrast)
                        .on_click(move |_, _, cx| {
                            Sidebar::send(&weak, SidebarEvent::ToggleIncreaseContrast, cx);
                        }),
                )
            });
            menu.item(PopupMenuItem::new("About Hull").action(Box::new(crate::ShowAbout)))
                .separator()
                .item(PopupMenuItem::new("Quit Hull").action(Box::new(crate::Quit)))
        },
    )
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
        SIDEBAR_RAIL_WIDTH
    } else {
        width - SIDEBAR_HEADER_INSET_X * 2.0
    };
    let project_name = props.project_name.clone();
    Button::new("hull-project-switcher")
        .ghost()
        .w(px(trigger_width))
        .h(px(SIDEBAR_HEADER_HEIGHT))
        .mx(px(SIDEBAR_HEADER_INSET_X))
        .px(px(0.))
        .when(compact, |this| {
            this.w(px(SIDEBAR_RAIL_WIDTH)).mx(px(0.)).justify_center()
        })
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
