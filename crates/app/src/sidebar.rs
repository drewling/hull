use hull_core::SeatView;
pub(crate) const SIDEBAR_WIDTH: f32 = 248.0;
pub(crate) const SIDEBAR_MIN_WIDTH: f32 = 220.0;
pub(crate) const SIDEBAR_MAX_WIDTH: f32 = 360.0;
pub(crate) const SIDEBAR_RAIL_WIDTH: f32 = 48.0;
pub(crate) const SWITCHER_WIDTH: f32 = 259.0;
pub(crate) const SEAT_ROW_HEIGHT: f32 = 36.0;
pub(crate) const SIDEBAR_ROW_PAD_X: f32 = 12.0;
pub(crate) const SIDEBAR_STATUS_SLOT: f32 = 16.0;
pub(crate) const SIDEBAR_STATUS_GAP: f32 = 6.0;
pub(crate) const SIDEBAR_NAV_ROW_HEIGHT: f32 = 28.0;
pub(crate) const PROJECT_LIST_ROW_HEIGHT: f32 = 28.0;
pub(crate) const SIDEBAR_HEADER_INSET_X: f32 = 12.0;
/// Gap between the sidebar edge and its rounded row highlights, and above the first row.
pub(crate) const SIDEBAR_ROW_INSET: f32 = 8.0;

mod list;
mod menu;
mod projects;
mod rail;
mod rows;

#[cfg(test)]
pub(crate) use projects::PROJECT_PAGE_SIZE;
pub(crate) use projects::load_consistent_project_window;

use std::{cell::RefCell, rc::Rc};

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, ScrollHandle, Styled, Task, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use hull_core::ProjectId;
use hull_core::ProjectListItem;
use menu::SwitcherMenu;
pub(crate) use menu::{OpenSwitcher, switcher_bindings};

use crate::away::footer::AwayFooterState;
use crate::decisions::InboxCountState;
use crate::runtime_data::RuntimeHostData;
use crate::theme::{ActiveHullTheme as _, spacing};

/// What the shell does for the sidebar: open a row, run a project command, or refresh the Inbox
/// count when the project list changed.
pub(crate) enum SidebarEvent {
    OpenProject {
        id: ProjectId,
        name: String,
    },
    AddProject,
    RenameProject(ProjectId),
    ArchiveProject {
        id: ProjectId,
        archived: bool,
        expected: Option<hull_core::Timestamp>,
        context_focus: Option<FocusHandle>,
    },
    OpenRoutines(ProjectId),
    OpenSeat(hull_core::SeatId),
    OpenHullChat,
    OpenSettings,
    ShowAwayBriefing,
    SetAway(bool),
    ProjectListLoaded,
    ProjectListFailed,
    ProjectsChanged(Vec<ProjectId>),
    ProjectLifecycleChanged(Vec<ProjectId>),
}

/// The row that is highlighted as the open destination.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Active {
    #[default]
    Other,
    HullChat,
    Inbox,
    Project,
    Seat,
    Settings,
}

#[derive(Clone)]
pub(crate) enum SeatList {
    Loading,
    Unavailable,
    Ready(Vec<SeatView>),
}

/// Where keyboard focus sits in a wide window.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum WideFocus {
    #[default]
    Other,
    Roster,
}

/// Shell state the sidebar draws. The shell refreshes it after every state change.
#[derive(Clone)]
pub(crate) struct SidebarProps {
    pub project_name: String,
    pub selected_project: Option<ProjectId>,
    pub active: Active,
    pub selected_seat: Option<hull_core::SeatId>,
    pub rail_index: usize,
    pub keyboard_navigation: bool,
    pub narrow_detail_focus: bool,
    pub overlay: bool,
    pub collapsed: bool,
    pub wide_focus: WideFocus,
    pub roster_focus: FocusHandle,
    pub seats: SeatList,
    pub no_seats: bool,
    pub screen_loading: bool,
    pub root_issue: Option<(&'static str, &'static str)>,
    pub needs_you: Option<usize>,
    pub inbox: InboxCountState,
    pub chat_unread: bool,
    pub away: AwayFooterState,
    pub command_busy: bool,
    pub notice: Option<String>,
    pub switcher_active: bool,
}

/// The project list, the current project's seats and the destinations around them.
pub(crate) struct Sidebar {
    data: Option<RuntimeHostData>,
    projects: Vec<ProjectListItem>,
    pub(crate) next_offset: Option<usize>,
    loading: bool,
    refreshing: bool,
    error: bool,
    page_task: Option<Task<()>>,
    loading_offset: Option<usize>,
    failed_offset: Option<usize>,
    event_task: Option<Task<()>>,
    menu_project: Option<ProjectId>,
    switcher_menu: Rc<RefCell<Option<Entity<SwitcherMenu>>>>,
    switcher_open: bool,
    width: f32,
    props: Option<SidebarProps>,
    seat_focus_handles: Vec<FocusHandle>,
    list_scroll: ScrollHandle,
    scrolled_focus: std::cell::Cell<Option<(ProjectId, hull_core::SeatId, usize, Pixels)>>,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub(crate) fn new(projects: Vec<ProjectListItem>) -> Self {
        Self {
            data: None,
            projects,
            next_offset: None,
            loading: false,
            refreshing: false,
            error: false,
            page_task: None,
            loading_offset: None,
            failed_offset: None,
            event_task: None,
            menu_project: None,
            switcher_menu: Rc::new(RefCell::new(None)),
            switcher_open: false,
            width: SIDEBAR_WIDTH,
            props: None,
            seat_focus_handles: Vec::new(),
            list_scroll: ScrollHandle::new(),
            scrolled_focus: std::cell::Cell::new(None),
        }
    }

    pub(crate) fn projects(&self) -> &[ProjectListItem] {
        &self.projects
    }

    pub(crate) fn loaded_project_count(&self) -> Option<usize> {
        (self.data.is_some() && !self.loading && !self.refreshing && !self.error)
            .then_some(self.projects.len())
    }

    pub(crate) fn has_no_projects(&self) -> bool {
        self.data.is_some() && !self.loading && !self.error && self.projects.is_empty()
    }

    pub(crate) fn width(&self) -> f32 {
        self.width
    }

    pub(crate) fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            cx.notify();
        }
    }

    pub(crate) fn compact_rail_underlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(props) = self.props.clone() else {
            return div().into_any_element();
        };
        self.render_rail(&props, window, cx, true)
    }

    pub(crate) fn titlebar_switcher(
        &self,
        width: f32,
        return_focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(props) = &self.props else {
            return div().into_any_element();
        };
        let wrapper_focused = return_focus.is_focused(window) && window.last_input_was_keyboard();
        self.switcher(props, width, wrapper_focused, return_focus, cx)
    }

    pub(crate) fn projected_hull_unread(&self) -> bool {
        self.props.as_ref().is_some_and(|props| props.chat_unread)
    }

    fn matches_rendered_host(&self, rendered: Option<&RuntimeHostData>) -> bool {
        self.data
            .as_ref()
            .zip(rendered)
            .is_some_and(|(current, rendered)| current.same_host(rendered))
    }

    pub(crate) fn set_props(&mut self, props: SidebarProps) {
        self.props = Some(props);
    }

    pub(crate) fn move_focused_seat(
        &self,
        down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let current = self
            .seat_focus_handles
            .iter()
            .position(|focus| focus.is_focused(window))?;
        let last = self.seat_focus_handles.len().saturating_sub(1);
        let target = if down {
            current.saturating_add(1).min(last)
        } else {
            current.saturating_sub(1)
        };
        self.seat_focus_handles.get(target)?.focus(window, cx);
        Some(target)
    }

    pub(crate) fn set_switcher_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.switcher_open = open;
        cx.notify();
    }

    pub(crate) fn toggle_switcher(&mut self, cx: &mut Context<Self>) {
        self.set_switcher_open(!self.switcher_open, cx);
    }

    fn send(weak: &WeakEntity<Self>, event: SidebarEvent, cx: &mut App) {
        // The view or window may already be closed.
        weak.update(cx, |_, cx| cx.emit(event)).ok();
    }
}

fn sidebar_surface(overlay: bool, cx: &App) -> gpui::Rgba {
    let surface = cx.hull_theme().surface;
    if !overlay && crate::sidebar_material_enabled() {
        surface.opacity(crate::theme::SIDEBAR_MATERIAL_OPACITY)
    } else {
        surface
    }
}

/// The sidebar while it opens or closes: the expanded panel and the rail share one clipped frame
/// and cross-fade as its width moves, so labels and icons fade instead of snapping.
pub(crate) fn sidebar_transition(
    width: f32,
    progress: f32,
    expanded: AnyElement,
    rail: AnyElement,
    cx: &App,
) -> AnyElement {
    let layer = |panel: AnyElement, opacity: f32| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .h_full()
            .opacity(opacity)
            .child(panel)
    };
    div()
        .relative()
        .w(px(
            SIDEBAR_RAIL_WIDTH + (width - SIDEBAR_RAIL_WIDTH) * progress
        ))
        .h_full()
        .flex_none()
        .overflow_hidden()
        .bg(sidebar_surface(false, cx))
        .child(layer(rail, 1. - progress))
        .child(layer(expanded, progress))
        .into_any_element()
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(props) = self.props.clone() else {
            return div().into_any_element();
        };
        let narrow = window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT);
        let rail = props.collapsed || (!props.overlay && narrow);
        if narrow || props.overlay {
            return if rail {
                self.render_rail(&props, window, cx, false)
            } else {
                self.render_expanded(&props, window, cx)
            };
        }
        let progress =
            crate::interaction_motion::panel_progress("sidebar-split", !rail, window, cx);
        if progress == 0. {
            return self.render_rail(&props, window, cx, false);
        }
        if progress == 1. {
            return self.render_expanded(&props, window, cx);
        }
        // Whichever panel the sidebar is heading to renders last, so it owns focus and row handles.
        let (expanded, rail_panel) = if rail {
            let expanded = self.render_expanded(&props, window, cx);
            (expanded, self.render_rail(&props, window, cx, false))
        } else {
            let rail_panel = self.render_rail(&props, window, cx, true);
            (self.render_expanded(&props, window, cx), rail_panel)
        };
        sidebar_transition(self.width, progress, expanded, rail_panel, cx)
    }
}

impl Sidebar {
    fn render_expanded(
        &mut self,
        props: &SidebarProps,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.seat_focus_handles.clear();
        let theme = cx.hull_theme();
        let width = if props.overlay {
            SIDEBAR_WIDTH
        } else {
            self.width
        };
        let weak = cx.weak_entity();
        let roster_focus =
            props.keyboard_navigation && (props.overlay || props.wide_focus == WideFocus::Roster);
        let chat = rows::hull_chat_row(window, cx, false, props, &weak);
        let sidebar = div()
            .w(px(width))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .px(px(SIDEBAR_ROW_INSET))
            .pt(px(SIDEBAR_ROW_INSET))
            .bg(sidebar_surface(props.overlay, cx))
            .when(props.overlay, |sidebar| {
                sidebar.border_r_1().border_color(theme.border)
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XXS))
                    .child(chat)
                    .child(rows::inbox_row(
                        props.active == Active::Inbox,
                        props.inbox,
                        cx,
                    )),
            )
            .child(self.project_list(
                props,
                (width - SIDEBAR_ROW_INSET * 2.0, roster_focus),
                window,
                cx,
            ));
        let footer = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XXS))
            .pb(px(spacing::ICON_GAP))
            .child(rows::away_footer(props.away, &weak, cx))
            .child(rows::settings_row(
                props.active == Active::Settings,
                false,
                None,
                &weak,
                cx,
            ));
        #[cfg(test)]
        let footer = footer.debug_selector(|| "sidebar-footer".to_owned());
        sidebar.child(footer).into_any_element()
    }

    fn render_rail(
        &mut self,
        props: &SidebarProps,
        window: &mut Window,
        cx: &mut Context<Self>,
        underlay: bool,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let weak = cx.weak_entity();
        let roster_focus = props.keyboard_navigation && !props.narrow_detail_focus && !underlay;
        let handles = RailFocusHandles::new(window, cx);
        let footer = rail::footer(
            props.away,
            props.active == Active::Settings,
            &weak,
            &handles,
            cx,
        );
        let (seat_list, seat_focus_handles) =
            rail::seat_list(props, roster_focus, &handles.seat_scroll, window, cx);
        self.seat_focus_handles = seat_focus_handles;
        let sidebar = div()
            .w(px(SIDEBAR_RAIL_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(sidebar_surface(false, cx))
            .pt(px(spacing::XS))
            .border_r_1()
            .border_color(theme.border)
            .child(rows::hull_chat_row(window, cx, true, props, &weak))
            .child(rail::inbox_button(
                props.active == Active::Inbox,
                &handles.inbox,
                cx,
            ))
            .child(seat_list)
            .child(div().flex_1())
            .child(footer);
        if underlay {
            sidebar.into_any_element()
        } else {
            sidebar
                .track_focus(&props.roster_focus)
                .tab_group()
                .tab_stop(false)
                .into_any_element()
        }
    }
}

struct RailFocusHandles {
    pub(super) seat_scroll: ScrollHandle,
    pub(super) inbox: FocusHandle,
    pub(super) away: FocusHandle,
    pub(super) briefing: FocusHandle,
    pub(super) settings: FocusHandle,
}

impl RailFocusHandles {
    fn new(window: &mut Window, cx: &mut Context<Sidebar>) -> Self {
        Self {
            seat_scroll: window
                .use_keyed_state("seat-rail-scroll", cx, |_, _| ScrollHandle::new())
                .read(cx)
                .clone(),
            inbox: window
                .use_keyed_state("rail-inbox-focus", cx, |_, cx| {
                    cx.focus_handle().tab_stop(true)
                })
                .read(cx)
                .clone(),
            away: window
                .use_keyed_state("rail-away-focus", cx, |_, cx| {
                    cx.focus_handle().tab_stop(true)
                })
                .read(cx)
                .clone(),
            briefing: window
                .use_keyed_state("rail-briefing-focus", cx, |_, cx| {
                    cx.focus_handle().tab_stop(true)
                })
                .read(cx)
                .clone(),
            settings: window
                .use_keyed_state("rail-settings-focus", cx, |_, cx| {
                    cx.focus_handle().tab_stop(true)
                })
                .read(cx)
                .clone(),
        }
    }
}
