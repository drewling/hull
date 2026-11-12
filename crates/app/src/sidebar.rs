use hull_core::SeatView;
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
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, IntoElement, ParentElement,
    Render, Styled, Task, WeakEntity, Window, WindowAppearance, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::menu::PopupMenu;
use hull_core::ProjectId;
use hull_core::ProjectListItem;

use crate::away::footer::AwayFooterState;
use crate::decisions::InboxCountState;
use crate::runtime_data::RuntimeHostData;
use crate::theme::{ActiveHullTheme as _, SIDEBAR_RAIL_WIDTH, SIDEBAR_WIDTH};

/// What the shell does for the sidebar: open a row, run a project command, or refresh the Inbox
/// count when the project list changed.
pub(crate) enum SidebarEvent {
    OpenProject { id: ProjectId, name: String },
    AddProject,
    RenameProject(ProjectId),
    ArchiveProject { id: ProjectId, archived: bool },
    OpenRoutines(ProjectId),
    OpenSeat(hull_core::SeatId),
    OpenHullChat,
    OpenSettings,
    ShowAwayBriefing,
    SetAway(bool),
    SetAppearance(Option<WindowAppearance>),
    ToggleIncreaseContrast,
    ProjectListLoaded,
    ProjectListFailed,
    ProjectsChanged(Vec<ProjectId>),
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
    Switcher,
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
    pub appearance: Option<WindowAppearance>,
    pub increase_contrast: bool,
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
    event_task: Option<Task<()>>,
    menu_project: Option<ProjectId>,
    switcher_menu: Rc<RefCell<Option<Entity<PopupMenu>>>>,
    switcher_open: bool,
    width: f32,
    props: Option<SidebarProps>,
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
            event_task: None,
            menu_project: None,
            switcher_menu: Rc::new(RefCell::new(None)),
            switcher_open: false,
            width: SIDEBAR_WIDTH,
            props: None,
        }
    }

    pub(crate) fn projects(&self) -> &[ProjectListItem] {
        &self.projects
    }

    pub(crate) fn has_no_projects(&self) -> bool {
        self.data.is_some() && !self.loading && !self.error && self.projects.is_empty()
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
        self.render_rail(props, window, cx, true)
    }

    pub(crate) fn titlebar_switcher(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(props) = &self.props else {
            return div().into_any_element();
        };
        self.switcher(props, width, Focus::new(props, false).switcher, cx)
    }

    pub(crate) fn set_props(&mut self, props: SidebarProps) {
        self.props = Some(props);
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

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(props) = self.props.clone() else {
            return div().into_any_element();
        };
        let rail = props.collapsed || (!props.overlay && window.bounds().size.width < px(960.));
        if rail {
            return self.render_rail(props, window, cx, false);
        }
        self.render_expanded(props, window, cx)
    }
}

impl Sidebar {
    fn render_expanded(
        &mut self,
        props: SidebarProps,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let width = if props.overlay {
            SIDEBAR_WIDTH
        } else {
            self.width
        };
        let weak = cx.weak_entity();
        let focus = Focus::new(&props, false);
        let chat = rows::hull_chat_row(window, cx, false, &props, &weak);
        let sidebar = div()
            .w(px(width))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(theme.surface)
            .when(props.overlay, |sidebar| {
                sidebar.border_r_1().border_color(theme.border)
            })
            .child(chat)
            .child(rows::inbox_row(
                props.active == Active::Inbox,
                props.inbox,
                cx,
            ))
            .child(self.project_list(&props, width, focus.roster, &weak, cx))
            .child(div().flex_1());
        let footer = div()
            .w_full()
            .flex()
            .flex_col()
            .child(rows::away_footer(props.away, false, &weak, cx))
            .child(rows::settings_row(
                props.active == Active::Settings,
                false,
                &weak,
                cx,
            ));
        sidebar.child(footer).into_any_element()
    }

    fn render_rail(
        &mut self,
        props: SidebarProps,
        window: &mut Window,
        cx: &mut Context<Self>,
        underlay: bool,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let weak = cx.weak_entity();
        let focus = Focus::new(&props, true);
        let roster_focus = focus.roster && !underlay;
        let footer = div()
            .w_full()
            .flex()
            .flex_col()
            .pb(px(crate::theme::spacing::SM))
            .child(rail::away_footer(props.away, &weak, cx))
            .child(rows::settings_row(
                props.active == Active::Settings,
                true,
                &weak,
                cx,
            ));
        let sidebar = div()
            .w(px(SIDEBAR_RAIL_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(theme.surface)
            .border_r_1()
            .border_color(theme.border)
            .child(rows::hull_chat_row(window, cx, true, &props, &weak))
            .child(rail::inbox_button(props.active == Active::Inbox, cx))
            .child(rail::seat_list(&props, roster_focus, &weak))
            .child(div().flex_1())
            .child(footer);
        sidebar.into_any_element()
    }
}

/// Which parts of the sidebar show a keyboard focus ring.
struct Focus {
    switcher: bool,
    roster: bool,
}

impl Focus {
    fn new(props: &SidebarProps, rail: bool) -> Self {
        let keyboard = props.keyboard_navigation;
        Self {
            switcher: keyboard && !rail && props.wide_focus == WideFocus::Switcher,
            roster: keyboard
                && if rail {
                    !props.narrow_detail_focus
                } else {
                    props.overlay || props.wide_focus == WideFocus::Roster
                },
        }
    }
}
