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

#[derive(Clone, PartialEq)]
pub(super) struct SwitcherData {
    pub projects: Vec<(ProjectId, String)>,
    pub selected: Option<ProjectId>,
    pub status: ProjectStatus,
    pub has_more: bool,
    pub add: AddState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Choice {
    Project(ProjectId),
    LoadMore,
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
    pending_page: Option<(usize, gpui::Point<gpui::Pixels>, gpui::Point<gpui::Pixels>)>,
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
        if self.pending_page.is_some_and(|(_, list, fallback)| {
            !self.focus.contains_focused(window, cx)
                || self.scroll.offset() != list
                || self.fallback_scroll.0.offset() != fallback
        }) {
            self.pending_page = None;
        }
        self.data = data;
        if let Some((previous_count, _, _)) = self.pending_page {
            match self.data.status {
                ProjectStatus::LoadingMore => {
                    cx.notify();
                    return;
                }
                ProjectStatus::Ready => {
                    self.pending_page = None;
                    self.highlighted = self
                        .data
                        .projects
                        .get(previous_count)
                        .or_else(|| {
                            (!self.data.has_more)
                                .then(|| self.data.projects.last())
                                .flatten()
                        })
                        .map(|(id, _)| Choice::Project(*id))
                        .or(Some(Choice::LoadMore));
                    if let Some(Choice::Project(id)) = self.highlighted {
                        if let Some(index) = self
                            .data
                            .projects
                            .iter()
                            .position(|(project, _)| *project == id)
                        {
                            self.scroll.scroll_to_item(index + 3);
                        }
                    }
                    self.fallback_reveal_pending.set(true);
                }
                ProjectStatus::Failed(_) => {
                    self.pending_page = None;
                    self.highlighted = Some(Choice::Retry);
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
                Choice::Retry | Choice::LoadMore => Some(3 + projects),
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
            Choice::LoadMore | Choice::Retry => {
                let pending = keyboard
                    && choice == Choice::LoadMore
                    && self.focus.contains_focused(window, cx);
                let count = self.data.projects.len();
                let started = self
                    .sidebar
                    .update(cx, |sidebar, cx| {
                        if choice == Choice::LoadMore {
                            sidebar.load_more(cx);
                        } else {
                            sidebar.retry(cx);
                        }
                        sidebar.loading_offset.is_some_and(|offset| offset > 0)
                    })
                    .unwrap_or(false);
                self.pending_page = (pending && started)
                    .then(|| (count, self.scroll.offset(), self.fallback_scroll.0.offset()));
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
