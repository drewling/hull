use hull_core::SeatView;
pub(crate) const SIDEBAR_WIDTH: f32 = 248.0;
pub(crate) const SIDEBAR_MIN_WIDTH: f32 = 220.0;
pub(crate) const SIDEBAR_MAX_WIDTH: f32 = 360.0;
pub(crate) const SIDEBAR_RAIL_WIDTH: f32 = 48.0;
pub(crate) const SWITCHER_WIDTH: f32 = 259.0;
pub(crate) const SIDEBAR_ROW_PAD_X: f32 = 12.0;
pub(crate) const SIDEBAR_STATUS_GAP: f32 = 6.0;
/// One row height and gap, from Hull chat to Settings.
pub(crate) const SIDEBAR_ROW_HEIGHT: f32 = 28.0;
pub(crate) const SIDEBAR_ROW_GAP: f32 = spacing::XXXS;
/// How long after a seat is added its row may still start its entrance, covering the first paint.
const SEAT_ENTRANCE_WINDOW: std::time::Duration = std::time::Duration::from_secs(1);
/// Gap between the sidebar edge and its rounded row highlights, and above the first row.
pub(crate) const SIDEBAR_ROW_INSET: f32 = 8.0;
/// The two left edges, measured inside the inset highlight: icons and headers, then labels, which
/// seat icons and pod names share.
const SIDEBAR_EDGE: f32 = SIDEBAR_ROW_PAD_X - spacing::XXXS / 2.0;
const SIDEBAR_LABEL_EDGE: f32 = SIDEBAR_ROW_PAD_X - spacing::XXXS
    + crate::theme::ICON_SIZE
    + spacing::XXXS
    + SIDEBAR_STATUS_GAP;
/// Where every count, dot and switch ends, measured in from its row's right edge.
const SIDEBAR_TRAILING_INSET: f32 = SIDEBAR_ROW_PAD_X - spacing::XXXS;
/// The margin that ends an icon button's glyph there too: half the button around the icon box,
/// and the 2 px Lucide leaves inside the box.
const SIDEBAR_TRAILING_BUTTON_INSET: f32 = SIDEBAR_TRAILING_INSET
    - (crate::theme::CONTROL_HEIGHT_SM - crate::theme::ICON_SIZE) / 2.0
    - spacing::XXXS;

mod list;
mod menu;
mod nav;
mod projects;
mod rail;
mod rows;
mod usage;

pub(crate) use projects::load_consistent_project_window;

use std::{cell::RefCell, rc::Rc};

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, ScrollHandle, Styled, Task, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::FocusableExt as _;
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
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
    OpenProjectInstructions(ProjectId),
    OpenProjectSecrets(ProjectId),
    ShowClearedResults(ProjectId),
    /// Asks for an existing folder to add to the project.
    AddProjectFolder(ProjectId),
    /// Removes an added folder from the project; its files stay on disk.
    RemoveProjectFolder(ProjectId, hull_core::ProjectFolder),
    ArchiveProject {
        id: ProjectId,
        archived: bool,
        expected: Option<hull_core::Timestamp>,
        context_focus: Option<FocusHandle>,
    },
    DeleteProject(ProjectId),
    OpenRoutines(ProjectId),
    StopTeam(ProjectId),
    LocateProjectFolder(ProjectId),
    OpenSeat(hull_core::SeatId),
    OpenHullChat,
    OpenSettings,
    ShowAwayBriefing,
    ClearAwayBriefing,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StopTeamState {
    Hidden,
    Ready(ProjectId),
    Stopping(ProjectId),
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
    pub screen_loading: bool,
    pub root_issue: Option<(&'static str, &'static str)>,
    /// The open project's folder is gone, so its menu offers Locate Folder…
    pub locate_folder: bool,
    pub needs_you: Option<usize>,
    pub inbox: InboxCountState,
    pub chat_unread: bool,
    /// Seats, and the projects holding them, with a reply the user has not seen.
    pub unread_seats: std::collections::HashSet<hull_core::SeatId>,
    pub unread_projects: std::collections::HashSet<ProjectId>,
    pub away: AwayFooterState,
    pub command_busy: bool,
    /// The open project while a seat there is running; true once a stop is under way.
    pub stop_team: StopTeamState,
    pub notice: Option<String>,
    pub switcher_active: bool,
}

/// The project list, the current project's seats and the destinations around them.
pub(crate) struct Sidebar {
    data: Option<RuntimeHostData>,
    projects: Vec<ProjectListItem>,
    loading: bool,
    refreshing: bool,
    error: bool,
    load_task: Option<Task<()>>,
    /// Each signed-in subscription and its limits once read.
    plan_usage: Vec<usage::Account>,
    usage_task: Option<Task<()>>,
    event_task: Option<Task<()>>,
    menu_project: Option<ProjectId>,
    switcher_menu: Rc<RefCell<Option<Entity<SwitcherMenu>>>>,
    switcher_open: bool,
    width: f32,
    props: Option<SidebarProps>,
    seat_focus_handles: Vec<FocusHandle>,
    list_scroll: ScrollHandle,
    scrolled_focus: std::cell::Cell<Option<(ProjectId, hull_core::SeatId, usize, Pixels)>>,
    /// The seats last listed for a project, so only seats added while the window is open animate in.
    listed_seats: Option<(ProjectId, std::collections::HashSet<hull_core::SeatId>)>,
    entering_seats: std::collections::HashMap<hull_core::SeatId, std::time::Instant>,
    /// Where each seat's icon slot paints in the rail and in the expanded list, so one icon per
    /// seat can travel between them as the sidebar opens and closes.
    rail_icons: rail::SeatIcons,
    list_icons: rail::SeatIcons,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub(crate) fn new(projects: Vec<ProjectListItem>) -> Self {
        Self {
            data: None,
            projects,
            loading: false,
            refreshing: false,
            error: false,
            load_task: None,
            plan_usage: Vec::new(),
            usage_task: None,
            event_task: None,
            menu_project: None,
            switcher_menu: Rc::new(RefCell::new(None)),
            switcher_open: false,
            width: SIDEBAR_WIDTH,
            props: None,
            seat_focus_handles: Vec::new(),
            list_scroll: ScrollHandle::new(),
            scrolled_focus: std::cell::Cell::new(None),
            listed_seats: None,
            entering_seats: std::collections::HashMap::new(),
            rail_icons: rail::SeatIcons::default(),
            list_icons: rail::SeatIcons::default(),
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
        self.render_panel(
            &props,
            nav::Morph {
                progress: 0.,
                rail: true,
            },
            true,
            window,
            cx,
        )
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

    fn matches_rendered_host(&self, rendered: Option<&RuntimeHostData>) -> bool {
        self.data
            .as_ref()
            .zip(rendered)
            .is_some_and(|(current, rendered)| current.same_host(rendered))
    }

    pub(crate) fn set_props(&mut self, props: SidebarProps, cx: &App) {
        // ponytail: an empty list is not remembered, so the first seat of an empty project and every
        // seat of a project still loading appear without motion.
        if let (Some(project), SeatList::Ready(seats)) = (props.selected_project, &props.seats)
            && !seats.is_empty()
        {
            let listed: std::collections::HashSet<_> = seats.iter().map(|seat| seat.seat).collect();
            let now = cx.background_executor().now();
            match &self.listed_seats {
                Some((known, previous)) if *known == project => self
                    .entering_seats
                    .extend(listed.difference(previous).map(|seat| (*seat, now))),
                _ => self.entering_seats.clear(),
            }
            self.entering_seats
                .retain(|_, added| now.duration_since(*added) < SEAT_ENTRANCE_WINDOW);
            self.listed_seats = Some((project, listed));
        }
        self.props = Some(props);
    }

    /// Whether a seat row should play its entrance: it was added to the open project moments ago.
    fn seat_entering(&self, seat: hull_core::SeatId, now: std::time::Instant) -> bool {
        self.entering_seats
            .get(&seat)
            .is_some_and(|added| now.duration_since(*added) < SEAT_ENTRANCE_WINDOW)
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

/// The one sidebar surface decision: material beside the content, solid as an overlay or under Reduce Transparency.
pub(crate) fn sidebar_surface(overlay: bool, cx: &App) -> gpui::Rgba {
    let surface = cx.hull_theme().surface;
    if !overlay && cx.hull_theme().sidebar_material() {
        surface.opacity(crate::theme::SIDEBAR_MATERIAL_OPACITY)
    } else {
        surface
    }
}

/// A kit button on a sidebar row. The kit's own fills are solid grey blocks on the see-through
/// sidebar, so it fills with `fill` instead: nothing for a row's own button, the tint for an icon.
fn row_button(button: Button, fill: gpui::Rgba, cx: &App) -> Button {
    // A row's own button has no fill: the row shows the press.
    let pressed = if fill.a > 0. {
        gpui::Hsla::from(cx.hull_theme().border_strong).opacity(0.3)
    } else {
        fill.into()
    };
    let style = ButtonCustomVariant::new(cx)
        .foreground(cx.hull_theme().text.into())
        .hover(fill.into())
        .active(pressed);
    button
        .custom(style)
        // A custom button adds an inner focus line, so it takes Hull's inset ring alone.
        .focus_ring(false)
        .focus_visible(crate::theme::inset_focus_ring(cx))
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
        let progress = if narrow || props.overlay {
            if rail { 0. } else { 1. }
        } else {
            crate::interaction_motion::panel_progress("sidebar-split", !rail, window, cx)
        };
        self.render_panel(&props, nav::Morph { progress, rail }, false, window, cx)
    }
}

impl Sidebar {
    /// The whole sidebar at `progress` (0 is the rail, 1 is expanded). Every entry is one element
    /// whose geometry follows the progress; the project list and the seat rail cross-fade.
    fn render_panel(
        &mut self,
        props: &SidebarProps,
        morph: nav::Morph,
        underlay: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let progress = morph.progress;
        // Between the layouts each seat's icon is drawn once, moving from its rail slot to its list
        // slot. The list draws its seats only for the open, unarchived selected project.
        let listed = props.selected_project.is_some_and(|selected| {
            self.projects
                .iter()
                .any(|project| project.id == selected && project.archived_at.is_none())
        });
        let travelling =
            listed && matches!(props.seats, SeatList::Ready(_)) && progress > 0. && progress < 1.;
        for icons in [&mut self.rail_icons, &mut self.list_icons] {
            icons.travelling = travelling;
            icons.slots.borrow_mut().clear();
        }
        let theme = cx.hull_theme();
        let weak = cx.weak_entity();
        let width = if props.overlay {
            SIDEBAR_WIDTH
        } else {
            self.width
        };
        let panel_width = nav::lerp(SIDEBAR_RAIL_WIDTH, width, progress);
        let handles = RailFocusHandles::new(window, cx);
        let rail_focus = props.keyboard_navigation && !props.narrow_detail_focus && !underlay;
        let list_focus =
            props.keyboard_navigation && (props.overlay || props.wide_focus == WideFocus::Roster);
        let nav = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(nav::lerp(0., SIDEBAR_ROW_GAP, progress)))
            .pt(px(SIDEBAR_ROW_INSET))
            .child(rows::hull_chat_row(window, cx, morph, props, &weak))
            .child(rows::inbox_row(
                props.active == Active::Inbox,
                props.inbox,
                morph,
                &handles.inbox,
                cx,
            ));
        self.seat_focus_handles.clear();
        let mut body = div().relative().flex_1().min_h_0().w_full();
        if progress > 0. || !morph.rail {
            body = body.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(width))
                    .px(px(SIDEBAR_ROW_INSET))
                    .flex()
                    .flex_col()
                    .opacity(progress)
                    .child(self.project_list(
                        props,
                        (width - SIDEBAR_ROW_INSET * 2.0, list_focus),
                        window,
                        cx,
                    )),
            );
        }
        if progress < 1. || morph.rail {
            let (seat_list, seat_focus_handles) = rail::seat_list(
                props,
                rail_focus,
                &handles.seat_scroll,
                &self.rail_icons,
                window,
                cx,
            );
            self.seat_focus_handles = seat_focus_handles;
            body = body.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(SIDEBAR_RAIL_WIDTH))
                    .flex()
                    .flex_col()
                    .opacity(1. - progress)
                    .child(seat_list),
            );
        }
        if let (true, SeatList::Ready(seats)) = (travelling, &props.seats) {
            body = body.child(rail::travelling_seat_icons(
                seats.clone(),
                self.rail_icons.slots.clone(),
                self.list_icons.slots.clone(),
                progress,
            ));
        }
        let footer = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(nav::lerp(spacing::XXS, SIDEBAR_ROW_GAP, progress)))
            // A hairline sets the footer apart from the project list.
            .border_t_1()
            .border_color(theme.border.opacity(progress))
            .pt(px(nav::lerp(0., spacing::XS, progress)))
            .pb(px(nav::lerp(spacing::XS, spacing::SM, progress)))
            .child(rows::away_row(props.away, morph, &handles.away, &weak, cx))
            .children(rows::briefing_row(
                props.away.briefing,
                morph,
                &handles.briefing,
                &weak,
                window,
                cx,
            ))
            .child(rows::settings_row(
                props.active == Active::Settings,
                morph,
                &handles.settings,
                &weak,
                cx,
            ));
        #[cfg(test)]
        let footer = footer.debug_selector(|| "sidebar-footer".to_owned());
        let panel = div()
            .relative()
            .w(px(panel_width))
            .h_full()
            .flex()
            .flex_col()
            .flex_none()
            .overflow_hidden()
            .bg(sidebar_surface(props.overlay, cx))
            .when(props.overlay, |panel| {
                panel.border_r_1().border_color(theme.border)
            })
            .child(nav)
            .child(body)
            .children(usage::rows(
                &self.plan_usage,
                morph,
                panel_width,
                window,
                cx,
            ))
            .child(footer)
            .when(!props.overlay, |panel| {
                // The rail's divider fades out as the sidebar opens.
                panel.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .w(px(1.))
                        .bg(theme.border.opacity(1. - progress)),
                )
            });
        if underlay || !morph.rail {
            panel.into_any_element()
        } else {
            panel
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
