use gpui::{
    App, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, WeakEntity, Window,
    WindowAppearance,
};
use hull_core::ProjectId;
use std::{cell::Cell, rc::Rc};

use super::super::{Sidebar, SidebarEvent};

mod render;

gpui::actions!(
    project_switcher,
    [Previous, Next, Open, CloseSubmenu, Activate, OpenSwitcher]
);

pub(crate) fn bindings() -> [gpui::KeyBinding; 8] {
    [
        gpui::KeyBinding::new("up", Previous, Some("ProjectSwitcher")),
        gpui::KeyBinding::new("down", Next, Some("ProjectSwitcher")),
        gpui::KeyBinding::new("right", Open, Some("ProjectSwitcher")),
        gpui::KeyBinding::new("left", CloseSubmenu, Some("ProjectSwitcher")),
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

#[derive(Clone, PartialEq)]
pub(super) struct SwitcherData {
    pub projects: Vec<(ProjectId, String)>,
    pub selected: Option<ProjectId>,
    pub status: ProjectStatus,
    pub has_more: bool,
    pub add: AddState,
    pub appearance: Option<WindowAppearance>,
    pub contrast: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Choice {
    Project(ProjectId),
    LoadMore,
    Retry,
    Add,
    Appearance,
    About,
    Quit,
    System,
    Light,
    Dark,
    Contrast,
}

pub(in crate::sidebar) struct SwitcherMenu {
    data: SwitcherData,
    sidebar: WeakEntity<Sidebar>,
    focus: FocusHandle,
    return_focus: FocusHandle,
    appearance_focus: FocusHandle,
    appearance_bounds: Rc<Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    highlighted: Option<Choice>,
    appearance_open: bool,
}

impl SwitcherMenu {
    pub(super) fn new(
        data: SwitcherData,
        sidebar: WeakEntity<Sidebar>,
        return_focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let highlighted = data
            .selected
            .map(Choice::Project)
            .or_else(|| data.projects.first().map(|(id, _)| Choice::Project(*id)));
        Self {
            data,
            sidebar,
            focus: cx.focus_handle(),
            return_focus,
            appearance_focus: cx.focus_handle(),
            appearance_bounds: Rc::new(Cell::new(None)),
            highlighted,
            appearance_open: false,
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
        if self.appearance_open {
            return vec![
                Choice::System,
                Choice::Light,
                Choice::Dark,
                Choice::Contrast,
            ];
        }
        self.root_choices()
    }

    fn root_choices(&self) -> Vec<Choice> {
        let mut choices = self
            .data
            .projects
            .iter()
            .map(|(id, _)| Choice::Project(*id))
            .collect::<Vec<_>>();
        match self.data.status {
            ProjectStatus::Failed(_) => choices.push(Choice::Retry),
            ProjectStatus::Ready if self.data.has_more => choices.push(Choice::LoadMore),
            _ => {}
        }
        if self.data.add == AddState::Ready {
            choices.push(Choice::Add);
        }
        choices.extend([Choice::Appearance, Choice::About, Choice::Quit]);
        choices
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let choices = self.choices();
        let current = self
            .highlighted
            .and_then(|value| choices.iter().position(|item| *item == value));
        self.highlighted = crate::list_nav::step_wrapping(current, choices.len(), forward)
            .and_then(|index| choices.get(index).copied());
        cx.notify();
    }

    fn activate(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        if !self.choices().contains(&choice)
            && !(self.appearance_open && self.root_choices().contains(&choice))
        {
            return;
        }
        match choice {
            Choice::LoadMore | Choice::Retry => {
                drop(self.sidebar.update(cx, |sidebar, cx| {
                    if choice == Choice::LoadMore {
                        sidebar.load_more(cx);
                    } else {
                        sidebar.retry(cx);
                    }
                }));
            }
            Choice::Appearance => {
                self.appearance_open = true;
                self.highlighted = Some(match self.data.appearance {
                    None => Choice::System,
                    Some(WindowAppearance::Light | WindowAppearance::VibrantLight) => Choice::Light,
                    Some(WindowAppearance::Dark | WindowAppearance::VibrantDark) => Choice::Dark,
                });
                cx.notify();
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
            Choice::System | Choice::Light | Choice::Dark => {
                let appearance = match choice {
                    Choice::System => None,
                    Choice::Light => Some(WindowAppearance::Light),
                    _ => Some(WindowAppearance::Dark),
                };
                Sidebar::send(&self.sidebar, SidebarEvent::SetAppearance(appearance), cx);
                cx.emit(DismissEvent);
            }
            Choice::Contrast => {
                Sidebar::send(&self.sidebar, SidebarEvent::ToggleIncreaseContrast, cx);
                cx.emit(DismissEvent);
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

    fn close_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.appearance_open = false;
        self.highlighted = Some(Choice::Appearance);
        cx.notify();
    }
}

impl Focusable for SwitcherMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl EventEmitter<DismissEvent> for SwitcherMenu {}
