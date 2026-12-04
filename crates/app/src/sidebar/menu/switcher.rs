use gpui::{App, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, WeakEntity, Window};
use hull_core::ProjectId;

use super::super::{Sidebar, SidebarEvent};

mod render;

gpui::actions!(project_switcher, [Previous, Next, Activate, OpenSwitcher]);

pub(crate) fn bindings() -> [gpui::KeyBinding; 6] {
    [
        gpui::KeyBinding::new("up", Previous, Some("ProjectSwitcher")),
        gpui::KeyBinding::new("down", Next, Some("ProjectSwitcher")),
        gpui::KeyBinding::new("enter", Activate, Some("ProjectSwitcher")),
        gpui::KeyBinding::new("space", Activate, Some("ProjectSwitcher")),
        gpui::KeyBinding::new("space", OpenSwitcher, Some("ProjectSwitcherTrigger")),
        gpui::KeyBinding::new("enter", OpenSwitcher, Some("ProjectSwitcherTrigger")),
    ]
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ProjectStatus {
    Ready,
    Loading,
    LoadingMore,
    Failed(&'static str),
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum AddState {
    Ready,
    Busy,
}

pub(super) const ROW_HEIGHT: f32 = crate::theme::CONTROL_HEIGHT;
// Local, its divider and the Projects heading precede the rows.
const LIST_PREFIX_CHILDREN: usize = 3;

#[derive(Clone)]
pub(super) struct SwitcherData {
    pub projects: Vec<(ProjectId, String)>,
    pub selected: Option<ProjectId>,
    pub status: ProjectStatus,
    pub next_offset: Option<usize>,
    pub failed_offset: Option<usize>,
    pub host: Option<crate::runtime_data::RuntimeHostData>,
    pub add: AddState,
}

impl PartialEq for SwitcherData {
    fn eq(&self, other: &Self) -> bool {
        self.projects == other.projects
            && self.selected == other.selected
            && self.status == other.status
            && self.next_offset == other.next_offset
            && self.failed_offset == other.failed_offset
            && self.add == other.add
            && match (&self.host, &other.host) {
                (Some(left), Some(right)) => left.same_host(right),
                (None, None) => true,
                _ => false,
            }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Choice {
    Project(ProjectId),
    Retry(usize),
    Add,
    About,
    Quit,
}

pub(in crate::sidebar) struct SwitcherMenu {
    data: SwitcherData,
    sidebar: WeakEntity<Sidebar>,
    focus: FocusHandle,
    return_focus: FocusHandle,
    highlighted: Option<Choice>,
    pending_page: Option<(usize, bool, usize)>,
    scroll: gpui::ScrollHandle,
    pub(super) fallback_scroll: (gpui::ScrollHandle, std::rc::Rc<std::cell::Cell<bool>>),
    fallback_reveal_pending: std::rc::Rc<std::cell::Cell<bool>>,
    was_fallback: bool,
}

impl SwitcherMenu {
    pub(super) fn new(
        data: SwitcherData,
        sidebar: WeakEntity<Sidebar>,
        return_focus: FocusHandle,
        fallback_scroll: (gpui::ScrollHandle, std::rc::Rc<std::cell::Cell<bool>>),
        cx: &mut Context<Self>,
    ) -> Self {
        let highlighted = data
            .selected
            .map(Choice::Project)
            .or_else(|| data.projects.first().map(|(id, _)| Choice::Project(*id)));
        let scroll = gpui::ScrollHandle::new();
        if let Some(index) = data.selected.and_then(|selected| {
            data.projects
                .iter()
                .position(|(project, _)| *project == selected)
        }) {
            scroll.scroll_to_item(index + LIST_PREFIX_CHILDREN);
        }
        Self {
            data,
            sidebar,
            focus: cx.focus_handle(),
            return_focus,
            highlighted,
            pending_page: None,
            scroll,
            fallback_scroll,
            fallback_reveal_pending: std::rc::Rc::new(std::cell::Cell::new(false)),
            was_fallback: false,
        }
    }

    pub(super) fn update_data(
        &mut self,
        data: SwitcherData,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.data == data {
            return;
        }
        if let Some((_, keyboard, _)) = self.pending_page
            && (!self.host_matches(data.host.as_ref(), cx)
                || (keyboard && !self.focus.contains_focused(window, cx)))
        {
            self.pending_page = None;
        }
        self.data = data;
        if let Some((previous_count, keyboard, requested_offset)) = self.pending_page {
            match self.data.status {
                ProjectStatus::LoadingMore => {
                    cx.notify();
                    return;
                }
                ProjectStatus::Ready => {
                    self.pending_page = None;
                    if keyboard {
                        let index = if previous_count < self.data.projects.len() {
                            Some(previous_count)
                        } else if self.data.next_offset.is_some() {
                            None
                        } else {
                            self.data.projects.len().checked_sub(1)
                        };
                        self.highlighted = index
                            .and_then(|index| self.data.projects.get(index))
                            .map(|(id, _)| Choice::Project(*id));
                        if let Some(index) = index {
                            self.scroll.scroll_to_item(index + LIST_PREFIX_CHILDREN);
                        }
                        self.fallback_reveal_pending.set(true);
                    }
                }
                ProjectStatus::Failed(_) => {
                    self.pending_page = None;
                    if self.data.failed_offset == Some(requested_offset) {
                        self.highlighted = self.data.failed_offset.map(Choice::Retry);
                        self.scroll
                            .scroll_to_item(self.data.projects.len() + LIST_PREFIX_CHILDREN);
                        self.fallback_reveal_pending.set(true);
                    }
                }
                ProjectStatus::Loading => self.pending_page = None,
            }
        }
        if self
            .highlighted
            .is_some_and(|choice| !self.choices().contains(&choice))
        {
            self.highlighted = self.choices().first().copied();
        }
        cx.notify();
    }

    fn choices(&self) -> Vec<Choice> {
        self.root_choices()
    }

    fn host_matches(
        &self,
        rendered: Option<&crate::runtime_data::RuntimeHostData>,
        cx: &App,
    ) -> bool {
        if !self
            .data
            .host
            .as_ref()
            .zip(rendered)
            .is_some_and(|(current, rendered)| current.same_host(rendered))
        {
            return false;
        }
        self.sidebar
            .upgrade()
            .is_some_and(|sidebar| sidebar.read(cx).matches_rendered_host(rendered))
    }

    fn current_row(
        &self,
        choice: Choice,
        rendered: Option<&crate::runtime_data::RuntimeHostData>,
        cx: &App,
    ) -> bool {
        if !self.choices().contains(&choice) {
            return false;
        }
        match choice {
            Choice::Project(_) | Choice::Retry(_) => {
                self.host_matches(rendered, cx)
                    && self.sidebar.upgrade().is_some_and(|sidebar| {
                        let sidebar = sidebar.read(cx);
                        match choice {
                            Choice::Project(id) => sidebar
                                .projects
                                .iter()
                                .any(|project| project.id == id && project.archived_at.is_none()),
                            Choice::Retry(offset) => {
                                sidebar.error
                                    && sidebar.failed_offset == Some(offset)
                                    && !sidebar.loading
                                    && !sidebar.refreshing
                                    && sidebar.loading_offset.is_none()
                            }
                            _ => false,
                        }
                    })
            }
            Choice::Add | Choice::About | Choice::Quit => true,
        }
    }

    fn root_choices(&self) -> Vec<Choice> {
        let mut choices = self
            .data
            .projects
            .iter()
            .map(|(id, _)| Choice::Project(*id))
            .collect::<Vec<_>>();
        if matches!(self.data.status, ProjectStatus::Failed(_)) {
            choices.extend(self.data.failed_offset.map(Choice::Retry));
        }
        if self.data.add == AddState::Ready {
            choices.push(Choice::Add);
        }
        choices.extend([Choice::About, Choice::Quit]);
        choices
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.pending_page = None;
        let choices = self.choices();
        let current = self
            .highlighted
            .and_then(|value| choices.iter().position(|item| *item == value));
        self.highlighted = crate::list_nav::step_wrapping(current, choices.len(), forward)
            .and_then(|index| choices.get(index).copied());
        self.fallback_reveal_pending.set(true);
        if let Some(choice) = self.highlighted {
            let projects = self.data.projects.len();
            let index = match choice {
                Choice::Project(id) => self
                    .data
                    .projects
                    .iter()
                    .position(|(project, _)| *project == id)
                    .map(|index| LIST_PREFIX_CHILDREN + index),
                Choice::Retry(_) => Some(LIST_PREFIX_CHILDREN + projects),
                Choice::Add | Choice::About | Choice::Quit => None,
            };
            if let Some(index) = index {
                self.scroll.scroll_to_item(index);
            }
        }
        cx.notify();
    }

    fn activate(
        &mut self,
        choice: Choice,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.choices().contains(&choice) {
            return;
        }
        match choice {
            Choice::Retry(offset) => {
                if !self.host_matches(self.data.host.as_ref(), cx) {
                    return;
                }
                let keyboard_owned = keyboard && self.focus.contains_focused(window, cx);
                let count = self.data.projects.len();
                let started = self
                    .sidebar
                    .update(cx, |sidebar, cx| {
                        let was_loading = sidebar.loading_offset.is_some();
                        if !sidebar.error || sidebar.failed_offset != Some(offset) {
                            return false;
                        }
                        sidebar.retry(cx);
                        !was_loading && sidebar.loading_offset.is_some_and(|offset| offset > 0)
                    })
                    .unwrap_or(false);
                if started {
                    self.pending_page = Some((count, keyboard_owned, offset));
                } else if !keyboard_owned {
                    self.pending_page = None;
                }
            }
            Choice::Project(id) => self.open_project(id, cx),
            Choice::Add => {
                if !self.sidebar.upgrade().is_some_and(|sidebar| {
                    sidebar
                        .read(cx)
                        .props
                        .as_ref()
                        .is_some_and(|props| !props.command_busy)
                }) {
                    return;
                }
                Sidebar::send(&self.sidebar, SidebarEvent::AddProject, cx);
                cx.emit(DismissEvent);
            }
            Choice::About => {
                cx.emit(DismissEvent);
                window.dispatch_action(Box::new(crate::ShowAbout), cx);
            }
            Choice::Quit => {
                cx.emit(DismissEvent);
                window.dispatch_action(Box::new(crate::Quit), cx);
            }
        }
    }

    fn open_project(&self, id: ProjectId, cx: &mut Context<Self>) {
        if !self.host_matches(self.data.host.as_ref(), cx) {
            return;
        }
        let Some(sidebar) = self.sidebar.upgrade() else {
            return;
        };
        let Some(name) = sidebar
            .read(cx)
            .projects
            .iter()
            .find(|project| project.id == id && project.archived_at.is_none())
            .map(|project| project.name.clone())
        else {
            return;
        };
        Sidebar::send(&self.sidebar, SidebarEvent::OpenProject { id, name }, cx);
        cx.emit(DismissEvent);
    }
}

impl Focusable for SwitcherMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl EventEmitter<DismissEvent> for SwitcherMenu {}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        AppContext as _, InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
        TestAppContext,
    };

    #[gpui::test]
    fn switcher_loading_announces_one_named_status(cx: &mut TestAppContext) {
        use std::{cell::RefCell, rc::Rc};

        cx.update(crate::theme::init_test_app);
        let sidebar = Rc::new(RefCell::new(None));
        let holder = sidebar.clone();
        let (menu, window) = cx.add_window_view(move |_, cx| {
            let view = cx.new(|_| Sidebar::new(Vec::new()));
            *holder.borrow_mut() = Some(view.clone());
            SwitcherMenu::new(
                SwitcherData {
                    projects: Vec::new(),
                    selected: None,
                    status: ProjectStatus::Loading,
                    next_offset: None,
                    failed_offset: None,
                    host: None,
                    add: AddState::Ready,
                },
                view.downgrade(),
                cx.focus_handle(),
                (gpui::ScrollHandle::new(), Rc::default()),
                cx,
            )
        });
        for (status, label) in [
            (ProjectStatus::Loading, "Loading projects…"),
            (ProjectStatus::LoadingMore, "Loading more…"),
        ] {
            window.update(|window, cx| {
                menu.update(cx, |menu, cx| {
                    menu.data.status = status;
                    if status == ProjectStatus::LoadingMore {
                        menu.data.projects = vec![(ProjectId::new(), "Project".into())];
                    }
                    cx.notify();
                });
                window.draw(cx).clear(cx);
                let statuses = gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .filter(|item| item.role() == Some(gpui::Role::Status))
                    .collect::<Vec<_>>();
                assert_eq!(statuses.len(), 1);
                assert_eq!(statuses[0].label(), Some(label));
            });
        }
    }

    #[gpui::test]
    fn switcher_project_activation_uses_the_live_host_and_membership(cx: &mut TestAppContext) {
        use std::{
            cell::{Cell, RefCell},
            rc::Rc,
        };
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.bind_keys(bindings());
        });
        let (_root_a, _runtime_a, _executor_a, data_a) =
            crate::runtime_data::test_support::local_project_fixture();
        let (_root_b, _runtime_b, _executor_b, data_b) =
            crate::runtime_data::test_support::local_project_fixture();
        let host_a = data_a.host_data();
        let host_b = data_b.host_data();
        let id = ProjectId::new();
        let project = hull_core::ProjectListItem {
            id,
            name: "Current project".into(),
            root: "/tmp/sample".into(),
            created_at: hull_core::Timestamp::now(),
            order: 0,
            archived_at: None,
        };
        let holder = Rc::new(RefCell::new(None));
        let capture = holder.clone();
        let initial_host = host_a.clone();
        let initial_project = project.clone();
        let (menu, window) = cx.add_window_view(move |_, cx| {
            let sidebar = cx.new(|_| {
                let mut sidebar = Sidebar::new(vec![initial_project]);
                sidebar.data = Some(initial_host.clone());
                sidebar
            });
            *capture.borrow_mut() = Some(sidebar.clone());
            let data = SwitcherData {
                projects: vec![(id, "Current project".into())],
                selected: None,
                status: ProjectStatus::Ready,
                next_offset: None,
                failed_offset: None,
                host: Some(initial_host),
                add: AddState::Ready,
            };
            SwitcherMenu::new(
                data,
                sidebar.downgrade(),
                cx.focus_handle(),
                (gpui::ScrollHandle::new(), Rc::default()),
                cx,
            )
        });
        let sidebar = holder.borrow().clone().unwrap();
        let opens = Rc::new(Cell::new(0));
        let dismissals = Rc::new(Cell::new(0));
        window.update(|window, cx| {
            let count = opens.clone();
            window
                .subscribe(&sidebar, cx, move |_, event: &SidebarEvent, _, _| {
                    if matches!(event, SidebarEvent::OpenProject { .. }) {
                        count.set(count.get() + 1);
                    }
                })
                .detach();
            let count = dismissals.clone();
            window
                .subscribe(&menu, cx, move |_, _: &DismissEvent, _, _| {
                    count.set(count.get() + 1)
                })
                .detach();
            menu.focus_handle(cx).focus(window, cx);
            window.draw(cx).clear(cx);
        });
        let row = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Current project"))
                .expect("project row")
                .bounds()
        });
        window.update(|window, cx| {
            window.dispatch_event(
                MouseDownEvent {
                    position: row.center(),
                    button: MouseButton::Left,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            sidebar.update(cx, |sidebar, _| sidebar.data = Some(host_b.clone()));
            menu.update(cx, |menu, cx| {
                let mut data = menu.data.clone();
                data.host = Some(host_b.clone());
                menu.update_data(data, window, cx);
            });
            window.dispatch_event(
                MouseUpEvent {
                    position: row.center(),
                    button: MouseButton::Left,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
        });
        window.update(|_, _| {
            assert_eq!(
                opens.get(),
                0,
                "retained row must not open a replacement host"
            );
            assert_eq!(dismissals.get(), 0, "retained row must not dismiss");
        });
        window.simulate_keystrokes("enter");
        window.update(|_, _| {
            assert_eq!(opens.get(), 1, "redrawn current host opens by keyboard");
            assert_eq!(dismissals.get(), 1, "fresh selection dismisses");
        });
        opens.set(0);
        dismissals.set(0);
        window.update(|window, cx| {
            sidebar.update(cx, |sidebar, _| {
                sidebar.data = Some(host_a.clone());
            });
            menu.update(cx, |menu, cx| {
                let mut data = menu.data.clone();
                data.host = Some(host_a.clone());
                menu.update_data(data, window, cx);
                menu.focus.focus(window, cx);
            });
            window.draw(cx).clear(cx);
        });
        window.update(|window, cx| {
            sidebar.update(cx, |sidebar, _| sidebar.projects.clear());
            assert!(sidebar.read(cx).projects.is_empty());
            window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
        });
        window.update(|_, _| {
            assert_eq!(opens.get(), 0, "removed project must not open by keyboard");
            assert_eq!(dismissals.get(), 0, "removed project must not dismiss");
        });
        window.update(|window, cx| {
            sidebar.update(cx, |sidebar, _| sidebar.projects.push(project.clone()));
            window.draw(cx).clear(cx);
        });
        window.simulate_keystrokes("enter");
        window.update(|_, _| {
            assert_eq!(opens.get(), 1, "current project opens by keyboard");
            assert_eq!(dismissals.get(), 1, "current project dismisses");
        });
        window.simulate_click(row.center(), Modifiers::default());
        window.update(|_, _| {
            assert_eq!(opens.get(), 2, "current project opens by pointer");
            assert_eq!(dismissals.get(), 2, "current pointer selection dismisses");
        });
    }

    #[gpui::test]
    fn switcher_add_rechecks_live_project_command_busy(cx: &mut TestAppContext) {
        use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
        use crate::decisions::InboxCountState;
        use crate::sidebar::{Active, SeatList, SidebarProps, WideFocus};
        use std::{
            cell::{Cell, RefCell},
            rc::Rc,
        };
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.bind_keys(bindings());
        });
        let holder = Rc::new(RefCell::new(None));
        let capture = holder.clone();
        let (menu, window) = cx.add_window_view(move |_, cx| {
            let sidebar = cx.new(|cx| {
                let mut sidebar = Sidebar::new(Vec::new());
                sidebar.set_props(SidebarProps {
                    project_name: String::new(),
                    selected_project: None,
                    active: Active::HullChat,
                    selected_seat: None,
                    rail_index: 0,
                    keyboard_navigation: false,
                    narrow_detail_focus: false,
                    overlay: false,
                    collapsed: false,
                    wide_focus: WideFocus::Other,
                    roster_focus: cx.focus_handle(),
                    seats: SeatList::Ready(Vec::new()),
                    no_seats: true,
                    screen_loading: false,
                    root_issue: None,
                    needs_you: None,
                    inbox: InboxCountState::Ready(0),
                    chat_unread: false,
                    away: AwayFooterState {
                        status: AwayFooterStatus::Present,
                        busy: false,
                        briefing: AwayBriefingState::Hidden,
                    },
                    command_busy: false,
                    notice: None,
                    switcher_active: false,
                });
                sidebar
            });
            *capture.borrow_mut() = Some(sidebar.clone());
            let data = SwitcherData {
                projects: Vec::new(),
                selected: None,
                status: ProjectStatus::Ready,
                next_offset: None,
                failed_offset: None,
                host: None,
                add: AddState::Ready,
            };
            SwitcherMenu::new(
                data,
                sidebar.downgrade(),
                cx.focus_handle(),
                (gpui::ScrollHandle::new(), Rc::default()),
                cx,
            )
        });
        let sidebar = holder.borrow().clone().unwrap();
        let adds = Rc::new(Cell::new(0));
        let dismissals = Rc::new(Cell::new(0));
        window.update(|window, cx| {
            let count = adds.clone();
            window
                .subscribe(&sidebar, cx, move |_, event: &SidebarEvent, _, _| {
                    if matches!(event, SidebarEvent::AddProject) {
                        count.set(count.get() + 1);
                    }
                })
                .detach();
            let count = dismissals.clone();
            window
                .subscribe(&menu, cx, move |_, _: &DismissEvent, _, _| {
                    count.set(count.get() + 1)
                })
                .detach();
            menu.update(cx, |menu, cx| {
                menu.highlighted = Some(Choice::Add);
                menu.focus.focus(window, cx);
            });
            window.draw(cx).clear(cx);
        });
        let row = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Add project…"))
                .expect("Add project")
                .bounds()
        });
        window.update(|window, cx| {
            window.dispatch_event(
                MouseDownEvent {
                    position: row.center(),
                    button: MouseButton::Left,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            sidebar.update(cx, |sidebar, _| {
                sidebar.props.as_mut().unwrap().command_busy = true
            });
            window.dispatch_event(
                MouseUpEvent {
                    position: row.center(),
                    button: MouseButton::Left,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
        });
        window.update(|_, _| {
            assert_eq!(adds.get(), 0, "stale Add must not dispatch while busy");
            assert_eq!(dismissals.get(), 0, "stale Add must not dismiss while busy");
        });
        window.simulate_keystrokes("enter");
        window.update(|_, _| {
            assert_eq!(adds.get(), 0, "keyboard Add must not dispatch while busy");
            assert_eq!(
                dismissals.get(),
                0,
                "keyboard Add must not dismiss while busy"
            );
        });
        window.update(|_, cx| {
            sidebar.update(cx, |sidebar, _| {
                sidebar.props.as_mut().unwrap().command_busy = false
            })
        });
        window.simulate_keystrokes("enter");
        window.update(|_, _| {
            assert_eq!(adds.get(), 1, "fresh keyboard Add dispatches");
            assert_eq!(dismissals.get(), 1, "fresh keyboard Add dismisses");
        });
        window.simulate_click(row.center(), Modifiers::default());
        window.update(|_, _| {
            assert_eq!(adds.get(), 2, "fresh pointer Add dispatches");
            assert_eq!(dismissals.get(), 2, "fresh pointer Add dismisses");
        });
    }

    #[gpui::test]
    async fn scrolling_to_end_appends_real_project_continuation(cx: &mut TestAppContext) {
        use gpui::{ScrollDelta, ScrollWheelEvent, point, px, size};

        cx.executor().allow_parking();
        cx.update(crate::theme::init_test_app);
        let (root, runtime, executor, data) =
            crate::runtime_data::test_support::local_project_fixture();
        executor.block_on(async {
            for index in 1..14 {
                let path = root.path().join(format!("project-{index}"));
                std::fs::create_dir(&path).unwrap();
                runtime
                    .create_project(ProjectId::new(), format!("Project {index}"), path)
                    .await
                    .unwrap();
            }
        });
        let host = data.host_data();
        let first = executor.block_on(host.load_projects(0, 12)).unwrap();
        assert_eq!(first.projects.len(), 12);
        assert_eq!(first.next_offset, Some(12));
        let projects = first.projects;
        let initial = projects
            .iter()
            .map(|project| (project.id, project.name.clone()))
            .collect();
        let holder = std::rc::Rc::new(std::cell::RefCell::new(None));
        let capture = holder.clone();
        let (menu, window) = cx.add_window_view(move |_, cx| {
            let sidebar = cx.new(|_| {
                let mut sidebar = Sidebar::new(Vec::new());
                sidebar.data = Some(host.clone());
                sidebar.projects = projects;
                sidebar.next_offset = Some(12);
                sidebar
            });
            *capture.borrow_mut() = Some(sidebar.clone());
            SwitcherMenu::new(
                SwitcherData {
                    projects: initial,
                    selected: None,
                    status: ProjectStatus::Ready,
                    next_offset: Some(12),
                    failed_offset: None,
                    host: Some(host),
                    add: AddState::Ready,
                },
                sidebar.downgrade(),
                cx.focus_handle(),
                (gpui::ScrollHandle::new(), std::rc::Rc::default()),
                cx,
            )
        });
        let sidebar = holder.borrow().clone().unwrap();
        window.simulate_resize(size(px(400.), px(240.)));
        let viewport = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert_eq!(sidebar.read(cx).projects.len(), 12);
            menu.read(cx).scroll.bounds()
        });
        window.simulate_event(ScrollWheelEvent {
            position: viewport.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-10000.))),
            ..Default::default()
        });
        window
            .condition(&sidebar, |sidebar, _| sidebar.projects.len() == 14)
            .await;
        window.update(|_, cx| {
            let sidebar = sidebar.read(cx);
            assert!(sidebar.next_offset.is_none());
            assert!(!sidebar.error);
        });
    }

    #[gpui::test]
    fn footer_wheel_does_not_cancel_automatic_page_request(cx: &mut TestAppContext) {
        use gpui::{point, px, size};
        cx.executor().allow_parking();
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.bind_keys(bindings());
        });
        let (_root, _runtime, _executor, data) =
            crate::runtime_data::test_support::local_project_fixture();
        let host = data.host_data();
        let holder = std::rc::Rc::new(std::cell::RefCell::new(None));
        let capture = holder.clone();
        let (menu, window) = cx.add_window_view(move |_, cx| {
            let sidebar = cx.new(|_| {
                let mut sidebar = Sidebar::new(Vec::new());
                sidebar.data = Some(host.clone());
                sidebar.next_offset = Some(30);
                sidebar
            });
            *capture.borrow_mut() = Some(sidebar.clone());
            let data = SwitcherData {
                projects: (0..30)
                    .map(|index| (ProjectId::new(), format!("Project {index}")))
                    .collect(),
                selected: None,
                status: ProjectStatus::Ready,
                next_offset: Some(30),
                failed_offset: None,
                host: Some(host),
                add: AddState::Ready,
            };
            SwitcherMenu::new(
                data,
                sidebar.downgrade(),
                cx.focus_handle(),
                (gpui::ScrollHandle::new(), std::rc::Rc::default()),
                cx,
            )
        });
        let _sidebar = holder.borrow().clone().unwrap();
        window.simulate_resize(size(px(400.), px(240.)));
        let footer = window.update(|window, cx| {
            menu.focus_handle(cx).focus(window, cx);
            window.draw(cx).clear(cx);
            let footer = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Quit Hull"))
                .expect("pinned footer")
                .bounds();
            let bounds = menu.read(cx).scroll.bounds();
            assert!(
                menu.read(cx).scroll.max_offset().y > px(0.),
                "project list has a scroll range"
            );
            assert!(
                footer.top() >= px(0.) && footer.bottom() <= window.viewport_size().height,
                "footer is visible in the viewport"
            );
            assert!(
                !bounds.contains(&footer.center()),
                "footer is outside scrollable project list"
            );
            footer
        });
        window.update(|window, cx| {
            menu.read(cx)
                .scroll
                .scroll_to_item(30 + LIST_PREFIX_CHILDREN);
            window.draw(cx).clear(cx);
        });
        window.run_until_parked();
        window.update(|window, cx| {
            assert_eq!(
                menu.read(cx).pending_page,
                Some((30, false, 30)),
                "visible end starts automatic paging"
            );
            let offset = menu.read(cx).scroll.offset();
            window.dispatch_event(
                gpui::ScrollWheelEvent {
                    position: footer.center(),
                    delta: gpui::ScrollDelta::Lines(point(0., -1.)),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            assert_eq!(
                menu.read(cx).scroll.offset(),
                offset,
                "footer wheel does not move the list"
            );
            assert_eq!(
                menu.read(cx).pending_page,
                Some((30, false, 30)),
                "footer wheel must not cancel the pending page"
            );
            let scroll = &menu.read(cx).scroll;
            let max = scroll.max_offset().y;
            let before = scroll.offset().y.clamp(-max, px(0.));
            let direction = if before > -max { -1.0 } else { 1.0 };
            let position = scroll.bounds().center();
            window.dispatch_event(
                gpui::ScrollWheelEvent {
                    position,
                    delta: gpui::ScrollDelta::Lines(point(0., direction)),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            let after = menu.read(cx).scroll.offset().y.clamp(-max, px(0.));
            assert_ne!(before, after, "wheel over list actually moves it");
            assert_eq!(
                menu.read(cx).pending_page,
                None,
                "real wheel cancels pending keyboard reveal"
            );
        });
    }

    #[gpui::test]
    fn automatic_continuation_failure_keeps_retry_visible(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(crate::theme::init_test_app);
        for (width, user_scrolls) in [(120., false), (200., false), (120., true)] {
            let (_root, _runtime, _executor, data) =
                crate::runtime_data::test_support::local_project_fixture();
            let host = data.host_data();
            let holder = std::rc::Rc::new(std::cell::RefCell::new(None));
            let capture = holder.clone();
            let (menu, window) = cx.add_window_view(move |_, cx| {
                let sidebar = cx.new(|_| {
                    let mut sidebar = Sidebar::new(Vec::new());
                    sidebar.data = Some(host.clone());
                    sidebar.next_offset = Some(30);
                    sidebar
                });
                *capture.borrow_mut() = Some(sidebar.clone());
                SwitcherMenu::new(
                    SwitcherData {
                        projects: (0..30)
                            .map(|index| (ProjectId::new(), format!("Project {index}")))
                            .collect(),
                        selected: None,
                        status: ProjectStatus::Ready,
                        next_offset: Some(30),
                        failed_offset: None,
                        host: Some(host),
                        add: AddState::Ready,
                    },
                    sidebar.downgrade(),
                    cx.focus_handle(),
                    (gpui::ScrollHandle::new(), std::rc::Rc::default()),
                    cx,
                )
            });
            let _sidebar = holder.borrow().clone().unwrap();
            window.simulate_resize(gpui::size(gpui::px(width), gpui::px(240.)));
            window.update(|window, cx| {
                menu.read(cx)
                    .scroll
                    .scroll_to_item(30 + LIST_PREFIX_CHILDREN);
                window.draw(cx).clear(cx);
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
                assert!(
                    !gpui_kit::base::test_support::snapshots(window)
                        .iter()
                        .any(|item| item.label() == Some("Load more projects"))
                );
                menu.focus_handle(cx).focus(window, cx);
            });
            window.run_until_parked();
            window.update(|window, cx| {
                let focus_before = window.focused(cx);
                assert_eq!(menu.read(cx).pending_page, Some((30, false, 30)));
                if user_scrolls {
                    let scroll = &menu.read(cx).scroll;
                    let before = scroll.offset();
                    let position = scroll.bounds().center();
                    window.dispatch_event(
                        gpui::ScrollWheelEvent {
                            position,
                            delta: gpui::ScrollDelta::Lines(gpui::point(0., 1.)),
                            ..Default::default()
                        }
                        .to_platform_input(),
                        cx,
                    );
                    assert_ne!(menu.read(cx).scroll.offset(), before);
                    assert_eq!(menu.read(cx).pending_page, None);
                }
                let scroll_before_failure = menu.read(cx).scroll.offset();
                let mut data = menu.read(cx).data.clone();
                data.status = ProjectStatus::Failed("Couldn't load projects.");
                data.next_offset = None;
                data.failed_offset = Some(30);
                menu.update(cx, |menu, cx| menu.update_data(data, window, cx));
                window.draw(cx).clear(cx);
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
                let snapshots = gpui_kit::base::test_support::snapshots(window);
                let retry = snapshots
                    .iter()
                    .find(|item| item.label() == Some("Retry loading projects"))
                    .expect("Retry")
                    .bounds();
                if user_scrolls {
                    assert_eq!(menu.read(cx).scroll.offset(), scroll_before_failure);
                } else {
                    assert!(
                        menu.read(cx).scroll.bounds().contains(&retry.center()),
                        "Retry stays visible after the automatic request"
                    );
                    assert!(snapshots.iter().any(|item| {
                        item.label() == Some("Couldn't load projects.") && item.visible()
                    }));
                    assert!(
                        retry.bottom() <= menu.read(cx).scroll.bounds().bottom(),
                        "Retry must be fully visible after the explicit request"
                    );
                }
                assert_eq!(
                    window.focused(cx),
                    focus_before,
                    "pointer paging must not move focus"
                );
            });
        }
    }

    #[gpui::test]
    fn stale_switcher_page_rows_do_not_target_a_new_offset_or_host(cx: &mut TestAppContext) {
        cx.update(crate::theme::init_test_app);
        let (_root_a, _runtime_a, _executor_a, data_a) =
            crate::runtime_data::test_support::local_project_fixture();
        let (_root_b, _runtime_b, _executor_b, data_b) =
            crate::runtime_data::test_support::local_project_fixture();
        let host_a = data_a.host_data();
        let host_b = data_b.host_data();
        let holder = std::rc::Rc::new(std::cell::RefCell::new(None));
        let capture = holder.clone();
        let initial_host = host_a.clone();
        let (menu, window) = cx.add_window_view(move |_, cx| {
            let sidebar = cx.new(|_| {
                let mut sidebar = Sidebar::new(Vec::new());
                sidebar.data = Some(initial_host.clone());
                sidebar.error = true;
                sidebar.failed_offset = Some(4);
                sidebar
            });
            *capture.borrow_mut() = Some(sidebar.clone());
            let data = SwitcherData {
                projects: Vec::new(),
                selected: None,
                status: ProjectStatus::Failed("Failed"),
                next_offset: None,
                failed_offset: Some(4),
                host: Some(initial_host),
                add: AddState::Ready,
            };
            SwitcherMenu::new(
                data,
                sidebar.downgrade(),
                cx.focus_handle(),
                (gpui::ScrollHandle::new(), std::rc::Rc::default()),
                cx,
            )
        });
        let sidebar = holder.borrow().clone().unwrap();
        window.update(|window, cx| window.draw(cx).clear(cx));
        let retry = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Retry loading projects"))
                .expect("Retry")
                .bounds()
        });
        window.update(|window, cx| {
            let down = MouseDownEvent {
                position: retry.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            };
            let up = MouseUpEvent {
                position: retry.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            };
            window.dispatch_event(down.to_platform_input(), cx);
            sidebar.update(cx, |sidebar, _| sidebar.failed_offset = Some(8));
            window.dispatch_event(up.to_platform_input(), cx);
            assert!(
                sidebar.read(cx).loading_offset.is_none(),
                "stale Retry must not request a newer failed offset"
            );
        });
        window.update(|window, cx| {
            sidebar.update(cx, |sidebar, _| sidebar.failed_offset = Some(4));
            window.draw(cx).clear(cx);
            let down = MouseDownEvent {
                position: retry.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            };
            let up = MouseUpEvent {
                position: retry.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            };
            window.dispatch_event(down.to_platform_input(), cx);
            sidebar.update(cx, |sidebar, _| sidebar.data = Some(host_b.clone()));
            menu.update(cx, |menu, cx| {
                let mut data = menu.data.clone();
                data.host = Some(host_b.clone());
                menu.update_data(data, window, cx);
            });
            window.dispatch_event(up.to_platform_input(), cx);
            assert!(
                sidebar.read(cx).loading_offset.is_none(),
                "retained Retry must not target a replacement host"
            );
        });
        window.update(|window, cx| {
            sidebar.update(cx, |sidebar, _| {
                sidebar.data = Some(host_a.clone());
                sidebar.error = false;
                sidebar.failed_offset = None;
                sidebar.next_offset = Some(4);
            });
            menu.update(cx, |menu, cx| {
                let mut data = menu.data.clone();
                data.host = Some(host_a.clone());
                data.status = ProjectStatus::Ready;
                data.failed_offset = None;
                data.next_offset = Some(4);
                menu.update_data(data, window, cx);
            });
            window.draw(cx).clear(cx);
            sidebar.update(cx, |sidebar, _| sidebar.next_offset = Some(8));
        });
        window.run_until_parked();
        window.update(|_, cx| {
            assert!(
                sidebar.read(cx).loading_offset.is_none(),
                "stale visible sentinel must not request a newer offset"
            );
        });
        window.update(|window, cx| {
            sidebar.update(cx, |sidebar, _| {
                sidebar.error = true;
                sidebar.failed_offset = Some(0);
                sidebar.next_offset = None;
            });
            menu.update(cx, |menu, cx| {
                let mut data = menu.data.clone();
                data.status = ProjectStatus::Failed("Failed");
                data.failed_offset = Some(0);
                data.next_offset = None;
                menu.update_data(data, window, cx);
            });
            window.draw(cx).clear(cx);
        });
        let fresh = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Retry loading projects"))
                .expect("fresh Retry")
                .bounds()
        });
        window.update(|window, cx| {
            let down = MouseDownEvent {
                position: fresh.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            };
            let up = MouseUpEvent {
                position: fresh.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            };
            window.dispatch_event(down.to_platform_input(), cx);
            window.dispatch_event(up.to_platform_input(), cx);
            assert_eq!(
                sidebar.read(cx).loading_offset,
                Some(0),
                "fresh Retry starts its displayed page"
            );
        });
    }
}
