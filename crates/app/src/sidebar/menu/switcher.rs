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
    pub host: Option<crate::runtime_data::RuntimeHostData>,
    pub add: AddState,
}

impl PartialEq for SwitcherData {
    fn eq(&self, other: &Self) -> bool {
        self.projects == other.projects
            && self.selected == other.selected
            && self.status == other.status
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
    Retry,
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
            scroll,
            fallback_scroll,
            fallback_reveal_pending: std::rc::Rc::new(std::cell::Cell::new(false)),
            was_fallback: false,
        }
    }

    pub(super) fn update_data(&mut self, data: SwitcherData, cx: &mut Context<Self>) {
        if self.data == data {
            return;
        }
        self.data = data;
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
            Choice::Project(_) | Choice::Retry => {
                self.host_matches(rendered, cx)
                    && self.sidebar.upgrade().is_some_and(|sidebar| {
                        let sidebar = sidebar.read(cx);
                        match choice {
                            Choice::Project(id) => sidebar
                                .projects
                                .iter()
                                .any(|project| project.id == id && project.archived_at.is_none()),
                            Choice::Retry => {
                                sidebar.error && !sidebar.loading && !sidebar.refreshing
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
            choices.push(Choice::Retry);
        }
        if self.data.add == AddState::Ready {
            choices.push(Choice::Add);
        }
        choices.extend([Choice::About, Choice::Quit]);
        choices
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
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
                Choice::Retry => Some(LIST_PREFIX_CHILDREN + projects),
                Choice::Add | Choice::About | Choice::Quit => None,
            };
            if let Some(index) = index {
                self.scroll.scroll_to_item(index);
            }
        }
        cx.notify();
    }

    fn activate(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        if !self.choices().contains(&choice) {
            return;
        }
        match choice {
            Choice::Retry => {
                if !self.host_matches(self.data.host.as_ref(), cx) {
                    return;
                }
                // The view or window may already be closed.
                self.sidebar
                    .update(cx, |sidebar, cx| {
                        if sidebar.error {
                            sidebar.load(cx);
                        }
                    })
                    .ok();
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
            running: false,
            id,
            name: "Current project".into(),
            root: "/tmp/sample".into(),
            created_at: hull_core::Timestamp::now(),
            order: 0,
            archived_at: None,
            added_folders: Vec::new(),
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
                menu.update_data(data, cx);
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
                menu.update_data(data, cx);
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
    fn retained_switcher_retry_does_not_target_a_new_host(cx: &mut TestAppContext) {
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
                sidebar
            });
            *capture.borrow_mut() = Some(sidebar.clone());
            let data = SwitcherData {
                projects: Vec::new(),
                selected: None,
                status: ProjectStatus::Failed("Failed"),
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
            sidebar.update(cx, |sidebar, _| sidebar.data = Some(host_b.clone()));
            menu.update(cx, |menu, cx| {
                let mut data = menu.data.clone();
                data.host = Some(host_b.clone());
                menu.update_data(data, cx);
            });
            window.dispatch_event(up.to_platform_input(), cx);
            assert!(
                sidebar.read(cx).load_task.is_none(),
                "retained Retry must not target a replacement host"
            );
        });
        window.update(|window, cx| {
            sidebar.update(cx, |sidebar, _| sidebar.data = Some(host_a.clone()));
            menu.update(cx, |menu, cx| {
                let mut data = menu.data.clone();
                data.host = Some(host_a.clone());
                menu.update_data(data, cx);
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
            assert!(
                sidebar.read(cx).load_task.is_some(),
                "fresh Retry reads the list"
            );
        });
    }
}
