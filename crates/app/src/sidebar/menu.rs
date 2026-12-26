use gpui::{
    Anchor, AnyElement, Context, DismissEvent, Focusable as _, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Styled, WeakEntity, div, prelude::*, px,
};
use gpui_component::button::Button;
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_component::{
    Disableable, FocusableExt as _, Icon, IconName, Selectable, Sizable, h_flex, popover::Popover,
};

mod switcher;
use hull_core::ProjectId;
pub(super) use switcher::SwitcherMenu;
use switcher::{AddState, ProjectStatus, SwitcherData};
pub(crate) use switcher::{OpenSwitcher, bindings as switcher_bindings};

use super::{Sidebar, SidebarEvent, SidebarProps};
use crate::sidebar::SIDEBAR_RAIL_WIDTH;
use crate::theme::{ActiveHullTheme as _, CONTROL_RADIUS, ICON_SIZE_SM, spacing};

const SIDEBAR_HEADER_HEIGHT: f32 = 28.0;
const SIDEBAR_HEADER_GAP: f32 = 8.0;
const SIDEBAR_COMPACT_SWITCHER_WIDTH: f32 = 45.0;
const SIDEBAR_MARK_BOX_SIZE: f32 = 20.0;
const SIDEBAR_WORDMARK_SIZE: f32 = 13.0;

impl Sidebar {
    pub(super) fn switcher(
        &self,
        props: &SidebarProps,
        width: f32,
        wrapper_focused: bool,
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
        let button = switcher_button(props, width, menu_open, wrapper_focused, cx);
        let weak = cx.weak_entity();
        let data = SwitcherData {
            projects,
            selected: props.selected_project,
            status: if self.loading_offset.is_some_and(|offset| offset > 0) {
                ProjectStatus::LoadingMore
            } else if self.loading || self.refreshing || self.data.is_none() {
                ProjectStatus::Loading
            } else if self.error {
                ProjectStatus::Failed(
                    if self.failed_offset.is_some_and(|offset| offset > 0)
                        || self.projects.is_empty()
                    {
                        "Couldn't load projects."
                    } else {
                        "Couldn't refresh projects"
                    },
                )
            } else {
                ProjectStatus::Ready
            },
            next_offset: self.next_offset,
            failed_offset: self.failed_offset,
            host: self.data.clone(),
            add: if props.command_busy {
                AddState::Busy
            } else {
                AddState::Ready
            },
        };
        let menu_sidebar = weak.clone();
        let return_focus = return_focus.clone();
        let content_menu = self.switcher_menu.clone();
        let open_menu = self.switcher_menu.clone();
        let fallback_scroll = self
            .switcher_menu
            .borrow()
            .as_ref()
            .map(|menu| menu.read(cx).fallback_scroll.clone())
            .unwrap_or_default();
        let content_scroll = fallback_scroll.clone();
        Popover::new("hull-project-switcher-popover")
            .appearance(false)
            .trigger(button)
            .anchor(Anchor::TopLeft)
            .open(menu_open)
            .content(move |_, window, cx| {
                if let Some(menu) = content_menu.borrow().clone() {
                    menu.update(cx, |menu, cx| menu.update_data(data.clone(), window, cx));
                    return menu;
                }
                let menu = cx.new(|cx| {
                    SwitcherMenu::new(
                        data.clone(),
                        menu_sidebar.clone(),
                        return_focus.clone(),
                        content_scroll.clone(),
                        cx,
                    )
                });
                let focus_menu = menu.downgrade();
                let current_menu = std::rc::Rc::downgrade(&content_menu);
                let focus_sidebar = menu_sidebar.clone();
                let popover = cx.entity().downgrade();
                let focus_popover = popover.clone();
                let starting_focus = window.focused(cx);
                let menu_id = menu.entity_id();
                window.on_next_frame(move |window, cx| {
                    let (Some(menu), Some(cache), Some(popover), Some(sidebar)) = (
                        focus_menu.upgrade(),
                        current_menu.upgrade(),
                        focus_popover.upgrade(),
                        focus_sidebar.upgrade(),
                    ) else {
                        return;
                    };
                    let current = cache
                        .borrow()
                        .as_ref()
                        .is_some_and(|menu| menu.entity_id() == menu_id);
                    let focus = menu.focus_handle(cx);
                    if sidebar.read(cx).switcher_open
                        && popover.read(cx).is_open()
                        && current
                        && popover.focus_handle(cx).contains(&focus, window)
                        && window.focused(cx) == starting_focus
                    {
                        focus.focus(window, cx);
                    }
                });
                let dismiss_menu = std::rc::Rc::downgrade(&content_menu);
                window
                    .subscribe(&menu, cx, move |menu, _: &DismissEvent, window, cx| {
                        let current = dismiss_menu.upgrade().is_some_and(|cache| {
                            cache
                                .borrow()
                                .as_ref()
                                .is_some_and(|current| current.entity_id() == menu.entity_id())
                        });
                        if current
                            && let Some(popover) = popover.upgrade()
                            && popover.read(cx).is_open()
                        {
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
#[derive(Clone)]
pub(super) struct ProjectMenu {
    pub(super) id: ProjectId,
    pub(super) expected: Option<hull_core::Timestamp>,
    pub(super) busy: bool,
    pub(super) open: bool,
    pub(super) selected: bool,
    pub(super) host: Option<crate::runtime_data::RuntimeHostData>,
    /// Some while a seat in this project is running; true once a stop is under way.
    pub(super) stop_team: Option<bool>,
    /// The project's folder is missing and can be located again.
    pub(super) locate_folder: bool,
    /// Folders added beside the project's root; each can be removed from the menu.
    pub(super) added_folders: Vec<hull_core::ProjectFolder>,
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
    let button = crate::components::action_button(
        format!("project-menu-{id:?}"),
        crate::components::ActionVariant::Quiet,
        crate::components::ActionSize::Small,
    );
    super::row_button(button, cx.hull_theme().on_sidebar().selected, cx)
        .flex_none()
        .accessibility_label("Project actions")
        .tooltip("Project actions")
        .small()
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
        .dropdown_menu_with_anchor(Anchor::TopRight, move |popup, window, cx| {
            project_actions_menu(popup, menu.clone(), &menu_weak, None, window, cx)
        })
        .on_open_change(move |open, _, cx| {
            let open = *open;
            // The view or window may already be closed.
            open_weak
                .update(cx, |sidebar, cx| {
                    if open {
                        sidebar.menu_project = Some(id);
                    } else if sidebar.menu_project == Some(id) {
                        sidebar.menu_project = None;
                    }
                    cx.notify();
                })
                .ok();
        })
}

pub(super) fn project_actions_menu(
    popup: PopupMenu,
    menu: ProjectMenu,
    weak: &WeakEntity<Sidebar>,
    context_focus: Option<&gpui::FocusHandle>,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<PopupMenu>,
) -> PopupMenu {
    let ProjectMenu {
        id,
        expected,
        busy,
        host,
        stop_team,
        locate_folder,
        added_folders,
        ..
    } = menu;
    let active = expected.is_none();
    let item = |label: &'static str,
                event: fn(
        ProjectId,
        bool,
        Option<gpui::FocusHandle>,
        Option<hull_core::Timestamp>,
    ) -> SidebarEvent| {
        let weak = weak.clone();
        let context_focus = context_focus.cloned();
        let host = host.clone();
        PopupMenuItem::new(label)
            .disabled(busy)
            .on_click(move |click, _, cx| {
                let keyboard = matches!(click, gpui::ClickEvent::Keyboard(_));
                // The view or window may already be closed.
                weak.update(cx, |sidebar, cx| {
                    let current_host = sidebar.matches_rendered_host(host.as_ref());
                    let current_project = sidebar
                        .projects
                        .iter()
                        .any(|project| project.id == id && project.archived_at == expected);
                    let ready = sidebar
                        .props
                        .as_ref()
                        .is_some_and(|props| !props.command_busy);
                    if !current_host || !current_project || !ready {
                        return;
                    }
                    let focus = if keyboard {
                        context_focus.clone()
                    } else {
                        None
                    };
                    cx.emit(event(id, active, focus, expected));
                })
                .ok();
            })
    };
    let popup = match stop_team {
        Some(stopping) => popup
            .item(stop_team_item(id, stopping, weak))
            .item(PopupMenuItem::separator()),
        None => popup,
    };
    let popup = if locate_folder {
        popup
            .item(item("Locate Folder…", |id, _, _, _| {
                SidebarEvent::LocateProjectFolder(id)
            }))
            .item(PopupMenuItem::separator())
    } else {
        popup
    };
    let popup = popup
        .item(
            item("Routines", |id, _, _, _| SidebarEvent::OpenRoutines(id))
                .disabled(busy || !active),
        )
        .item(item("Rename", |id, _, _, _| {
            SidebarEvent::RenameProject(id)
        }))
        .item(
            item("Project instructions…", |id, _, _, _| {
                SidebarEvent::OpenProjectInstructions(id)
            })
            .disabled(busy || !active),
        )
        .item(
            item("Secrets…", |id, _, _, _| {
                SidebarEvent::OpenProjectSecrets(id)
            })
            .disabled(busy || !active),
        )
        .item(
            item("Show cleared results", |id, _, _, _| {
                SidebarEvent::ShowClearedResults(id)
            })
            .disabled(busy || !active),
        )
        .item(
            item("Add Folder…", |id, _, _, _| {
                SidebarEvent::AddProjectFolder(id)
            })
            .disabled(busy || !active),
        );
    let popup = if added_folders.is_empty() {
        popup
    } else {
        let (weak, host) = (weak.clone(), host.clone());
        popup.submenu(
            "Remove Folder from Project",
            window,
            cx,
            move |submenu, _, _| {
                added_folders.iter().fold(submenu, |submenu, folder| {
                    let (weak, host, folder) = (weak.clone(), host.clone(), folder.clone());
                    submenu.item(
                        PopupMenuItem::new(folder.name.clone())
                            .disabled(busy || !active)
                            .on_click(move |_, _, cx| {
                                // The view or window may already be closed.
                                weak.update(cx, |sidebar, cx| {
                                    // The folder may have been removed since the menu was drawn.
                                    let current = sidebar.matches_rendered_host(host.as_ref())
                                        && sidebar.projects.iter().any(|project| {
                                            project.id == id
                                                && project.archived_at == expected
                                                && project.added_folders.contains(&folder)
                                        })
                                        && sidebar
                                            .props
                                            .as_ref()
                                            .is_some_and(|props| !props.command_busy);
                                    if current {
                                        cx.emit(SidebarEvent::RemoveProjectFolder(
                                            id,
                                            folder.clone(),
                                        ));
                                    }
                                })
                                .ok();
                            }),
                    )
                })
            },
        )
    };
    popup
        .item(PopupMenuItem::separator())
        .item(item(
            if active { "Archive" } else { "Restore" },
            |id, active, context_focus, expected| SidebarEvent::ArchiveProject {
                id,
                archived: active,
                expected,
                context_focus,
            },
        ))
        .item(PopupMenuItem::separator())
        .item(
            item("Delete project…", |id, _, _, _| {
                SidebarEvent::DeleteProject(id)
            })
            .danger(),
        )
}

/// "Stop team" with its shortcut, first in the menu while a seat in the project is running.
fn stop_team_item(id: ProjectId, stopping: bool, weak: &WeakEntity<Sidebar>) -> PopupMenuItem {
    let weak = weak.clone();
    let label = if stopping { "Stopping…" } else { "Stop team" };
    PopupMenuItem::element(move |_, cx| {
        let shortcut = cx
            .try_global::<crate::keymap::KeymapState>()
            .and_then(|keymap| keymap.chord(crate::keymap::ActionId::StopTeam))
            .and_then(|chord| crate::keymap::parse_chord(chord).ok());
        gpui_component::h_flex()
            .w_full()
            .justify_between()
            .gap(px(spacing::MD))
            .child(label)
            .when_some(shortcut, |row, shortcut| {
                row.child(gpui_component::kbd::Kbd::new(shortcut).appearance(false))
            })
    })
    .accessibility_label(label)
    .disabled(stopping)
    .on_click(move |_, _, cx| {
        // The view or window may already be closed.
        weak.update(cx, |_, cx| cx.emit(SidebarEvent::StopTeam(id)))
            .ok();
    })
}

fn switcher_button(
    props: &SidebarProps,
    width: f32,
    menu_open: bool,
    wrapper_focused: bool,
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
    let selected = menu_open || (compact && props.switcher_active);
    gpui_component::button::Button::new("hull-project-switcher")
        .debug_selector(|| "project-switcher".to_owned())
        .ghost()
        .w(px(trigger_width))
        .h(px(SIDEBAR_HEADER_HEIGHT))
        .pl(px(spacing::XXS))
        .pr(px(spacing::XS))
        .when(compact, |this| this.justify_center())
        .rounded(px(CONTROL_RADIUS))
        .justify_start()
        .focus_ring(false)
        .when(selected, |this| this.bg(theme.selected))
        .when(compact, |this| this.tooltip("Project switcher"))
        .when(!menu_open, |this| {
            let focus_ring = crate::theme::inset_focus_ring(cx);
            let paint = move |style: gpui::StyleRefinement| {
                focus_ring(style.bg(if selected {
                    theme.selected
                } else {
                    theme.hover
                }))
            };
            if wrapper_focused {
                gpui_component::StyledExt::refine_style(this, &paint(Default::default()))
            } else {
                this.focus_visible(paint)
            }
        })
        .accessibility_label({
            let shortcut = cx
                .try_global::<crate::keymap::KeymapState>()
                .and_then(|keymap| keymap.chord(crate::keymap::ActionId::SwitchProject))
                .and_then(|chord| crate::keymap::parse_chord(chord).ok());
            match shortcut {
                Some(stroke) => format!(
                    "Project switcher, {project_name}. Press {} to open.",
                    crate::keymap::spoken_chord(&stroke).replace(' ', "-")
                ),
                None => format!("Project switcher, {project_name}."),
            }
        })
        .child(switcher_contents(props, width, cx))
}

/// Whether the folder tile fits beside the whole project name. A narrow sidebar gives its place
/// to the name.
fn switcher_tile_fits(name: &str, width: f32, cx: &gpui::App) -> bool {
    let text = cx.text_system();
    let font = text.resolve_font(&gpui::Font {
        weight: FontWeight::SEMIBOLD,
        ..gpui::font(".SystemUIFont")
    });
    let size = px(SIDEBAR_WORDMARK_SIZE);
    let name: f32 = name
        .chars()
        .map(|c| f32::from(text.layout_width(font, size, c)))
        .sum();
    let around = spacing::XXS + SIDEBAR_MARK_BOX_SIZE + SIDEBAR_HEADER_GAP * 2. + ICON_SIZE_SM;
    name + around + spacing::XS <= width
}

fn switcher_contents(props: &SidebarProps, width: f32, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.hull_theme();
    let compact = width <= SIDEBAR_RAIL_WIDTH;
    let tile = compact || switcher_tile_fits(&props.project_name, width, cx);
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .when(compact, gpui::Styled::justify_center)
        .gap(px(SIDEBAR_HEADER_GAP))
        .children(tile.then(|| {
            div()
                .size(px(SIDEBAR_MARK_BOX_SIZE))
                .rounded(px(CONTROL_RADIUS))
                .when(!compact, |tile| tile.bg(theme.raised))
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(IconName::Folder).text_color(theme.text_muted))
        }))
        .when(compact, |this| {
            this.child(
                Icon::new(IconName::ChevronsUpDown)
                    .size(px(ICON_SIZE_SM))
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
                    .size(px(ICON_SIZE_SM))
                    .text_color(theme.text_faint),
            )
        })
}
