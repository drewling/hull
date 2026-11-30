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

pub(super) const ROW_HEIGHT: f32 = 30.0;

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
    LoadMore(usize),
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
    pending_page: Option<usize>,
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
            scroll.scroll_to_item(index + 3);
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
        if self.pending_page.is_some() && !self.focus.contains_focused(window, cx) {
            self.pending_page = None;
        }
        self.data = data;
        if let Some(previous_count) = self.pending_page {
            match self.data.status {
                ProjectStatus::LoadingMore => {
                    cx.notify();
                    return;
                }
                ProjectStatus::Ready => {
                    self.pending_page = None;
                    let index = if previous_count < self.data.projects.len() {
                        Some(previous_count)
                    } else if self.data.next_offset.is_some() {
                        None
                    } else {
                        self.data.projects.len().checked_sub(1)
                    };
                    self.highlighted = index
                        .and_then(|index| self.data.projects.get(index))
                        .map(|(id, _)| Choice::Project(*id))
                        .or_else(|| self.data.next_offset.map(Choice::LoadMore));
                    if let Some(index) = index {
                        self.scroll.scroll_to_item(index + 3);
                    }
                    self.fallback_reveal_pending.set(true);
                }
                ProjectStatus::Failed(_) => {
                    self.pending_page = None;
                    self.highlighted = self.data.failed_offset.map(Choice::Retry);
                    self.scroll.scroll_to_item(self.data.projects.len() + 3);
                    self.fallback_reveal_pending.set(true);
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

    fn page_host_matches(
        &self,
        rendered: Option<&crate::runtime_data::RuntimeHostData>,
        cx: &App,
    ) -> bool {
        self.sidebar.upgrade().is_some_and(|sidebar| {
            sidebar
                .read(cx)
                .data
                .as_ref()
                .zip(rendered)
                .is_some_and(|(current, rendered)| current.same_host(rendered))
        })
    }

    fn root_choices(&self) -> Vec<Choice> {
        let mut choices = self
            .data
            .projects
            .iter()
            .map(|(id, _)| Choice::Project(*id))
            .collect::<Vec<_>>();
        match self.data.status {
            ProjectStatus::Failed(_) => choices.extend(self.data.failed_offset.map(Choice::Retry)),
            ProjectStatus::Ready => choices.extend(self.data.next_offset.map(Choice::LoadMore)),
            _ => {}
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
                    .map(|index| 3 + index),
                Choice::Retry(_) | Choice::LoadMore(_) => Some(3 + projects),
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
            Choice::LoadMore(_) | Choice::Retry(_) => {
                if !self.page_host_matches(self.data.host.as_ref(), cx) {
                    return;
                }
                let keyboard_owned = keyboard && self.focus.contains_focused(window, cx);
                let count = self.data.projects.len();
                let started = self
                    .sidebar
                    .update(cx, |sidebar, cx| {
                        let was_loading = sidebar.loading_offset.is_some();
                        match choice {
                            Choice::LoadMore(offset)
                                if !sidebar.error && sidebar.next_offset == Some(offset) =>
                            {
                                sidebar.load_more(cx)
                            }
                            Choice::Retry(offset)
                                if sidebar.error && sidebar.failed_offset == Some(offset) =>
                            {
                                sidebar.retry(cx)
                            }
                            _ => return false,
                        }
                        !was_loading && sidebar.loading_offset.is_some_and(|offset| offset > 0)
                    })
                    .unwrap_or(false);
                if keyboard_owned && started {
                    self.pending_page = Some(count);
                } else if !keyboard_owned {
                    self.pending_page = None;
                }
            }
            Choice::Project(id) => self.open_project(id, cx),
            Choice::Add => {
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
        if let Some((_, name)) = self
            .data
            .projects
            .iter()
            .find(|(project, _)| *project == id)
        {
            Sidebar::send(
                &self.sidebar,
                SidebarEvent::OpenProject {
                    id,
                    name: name.clone(),
                },
                cx,
            );
            cx.emit(DismissEvent);
        }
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
        });
        let more = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Load more projects"))
                .expect("Load more")
                .bounds()
        });
        window.update(|window, cx| {
            let down = MouseDownEvent {
                position: more.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            };
            let up = MouseUpEvent {
                position: more.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            };
            window.dispatch_event(down.to_platform_input(), cx);
            sidebar.update(cx, |sidebar, _| sidebar.next_offset = Some(8));
            window.dispatch_event(up.to_platform_input(), cx);
            assert!(
                sidebar.read(cx).loading_offset.is_none(),
                "stale Load more must not request a newer offset"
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
