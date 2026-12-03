use gpui::Context;
use hull_core::{ProjectListItem, ProjectListPage};

use super::{Sidebar, SidebarEvent};
use crate::runtime_data::{ProjectLoadError, RuntimeHostData};

pub(crate) const PROJECT_PAGE_SIZE: usize = 500;
const PROJECT_LIST_RELOAD_ATTEMPTS: usize = 4;

pub(crate) struct ProjectListWindow {
    pub(crate) projects: Vec<ProjectListItem>,
    next_offset: Option<usize>,
}

enum Refresh {
    Applied,
    Retry,
    Stale,
}

impl Sidebar {
    pub(super) fn show_project_failure(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(failure) = self.project_failure.clone() else {
            if self.announced_project_failure.take().is_some() {
                use crate::toast_stack::ToastWindowExt as _;
                window.remove_toast1::<Sidebar>("sidebar-projects", cx);
            }
            return;
        };
        if self
            .announced_project_failure
            .as_ref()
            .is_some_and(|seen| std::rc::Rc::ptr_eq(seen, &failure))
        {
            return;
        }
        let Some(offset) = self.failed_offset else {
            return;
        };
        let host = self.data.clone();
        let more = !self.projects.is_empty();
        self.announced_project_failure = Some(failure.clone());
        cx.on_next_frame(window, move |sidebar, window, cx| {
            use crate::toast_stack::ToastWindowExt as _;
            if !sidebar.error
                || sidebar.failed_offset != Some(offset)
                || !sidebar.matches_rendered_host(host.as_ref())
                || !sidebar
                    .project_failure
                    .as_ref()
                    .is_some_and(|current| std::rc::Rc::ptr_eq(current, &failure))
            {
                return;
            }
            let weak = cx.weak_entity();
            let dismissed = std::rc::Rc::new(std::cell::Cell::new(false));
            let dismissal = dismissed.clone();
            window.push_toast(
                crate::toast_stack::Notice::error()
                    .id1::<Sidebar>("sidebar-projects")
                    .message(if more {
                        "Could not load more projects."
                    } else {
                        "Could not load projects."
                    })
                    .persistent()
                    .with_dismiss("dismiss-sidebar-project-failure")
                    .on_dismiss(move |_, _| dismissal.set(true))
                    .action(move |_, _| {
                        let weak = weak.clone();
                        let host = host.clone();
                        let failure = failure.clone();
                        let dismissed = dismissed.clone();
                        crate::theme::toast_retry("retry-sidebar-projects").on_click(
                            move |_, window, cx| {
                                if dismissed.get() {
                                    return;
                                }
                                let started = weak
                                    .update(cx, |sidebar, cx| {
                                        if !sidebar.error
                                            || sidebar.failed_offset != Some(offset)
                                            || !sidebar.matches_rendered_host(host.as_ref())
                                            || !sidebar.project_failure.as_ref().is_some_and(
                                                |current| std::rc::Rc::ptr_eq(current, &failure),
                                            )
                                        {
                                            return false;
                                        }
                                        sidebar.retry(cx);
                                        true
                                    })
                                    .unwrap_or(false);
                                if started {
                                    window.remove_toast1::<Sidebar>("sidebar-projects", cx);
                                }
                            },
                        )
                    }),
                cx,
            );
        });
    }

    /// Reads the first page again and keeps following the project list from there.
    pub(crate) fn reload(&mut self, data: RuntimeHostData, cx: &mut Context<Self>) {
        // An earlier page or refresh may still be reading from the previous host.
        drop(self.page_task.take());
        drop(self.event_task.take());
        self.refreshing = false;
        self.data = Some(data.clone());
        self.follow_changes(data, cx);
        self.request_page(0, cx);
    }

    pub(super) fn load_more(&mut self, cx: &mut Context<Self>) {
        if let Some(offset) = self.next_offset {
            self.request_page(offset, cx);
        }
    }

    pub(super) fn retry(&mut self, cx: &mut Context<Self>) {
        self.request_page(self.failed_offset.unwrap_or(0), cx);
    }

    fn request_page(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.page_task.is_some() || self.refreshing {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.loading = true;
        self.loading_offset = Some(offset);
        self.error = false;
        self.project_failure = None;
        self.page_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_projects(offset, PROJECT_PAGE_SIZE).await;
            // The view or window may already be closed.
            this.update(cx, |sidebar, cx| sidebar.finish_page(offset, result, cx))
                .ok();
        }));
        cx.notify();
    }

    fn finish_page(
        &mut self,
        offset: usize,
        result: Result<ProjectListPage, ProjectLoadError>,
        cx: &mut Context<Self>,
    ) {
        self.loading = false;
        self.loading_offset = None;
        drop(self.page_task.take());
        match result {
            Ok(page) => {
                self.failed_offset = None;
                let first_page = offset == 0;
                if first_page {
                    let changed = lifecycle_changes(&self.projects, &page.projects);
                    if !changed.is_empty() {
                        cx.emit(SidebarEvent::ProjectLifecycleChanged(changed));
                    }
                    self.projects = page.projects;
                } else if offset == self.projects.len() {
                    self.projects.extend(page.projects);
                }
                self.next_offset = page.next_offset;
                self.error = false;
                if first_page {
                    cx.emit(SidebarEvent::ProjectListLoaded);
                }
            }
            Err(_) => {
                self.failed_offset = Some(offset);
                self.error = true;
                self.project_failure = Some(std::rc::Rc::new(()));
                cx.emit(SidebarEvent::ProjectListFailed);
            }
        }
        cx.notify();
    }

    fn follow_changes(&mut self, data: RuntimeHostData, cx: &mut Context<Self>) {
        let mut changes = data.subscribe_changes();
        self.event_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let project = match changes.recv().await {
                    Ok(hull_runtime::RuntimeChange::Data {
                        project,
                        decision: None,
                    }) => project,
                    Ok(
                        hull_runtime::RuntimeChange::Data {
                            decision: Some(_), ..
                        }
                        | hull_runtime::RuntimeChange::Run(_),
                    ) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        this.update(cx, |sidebar, cx| {
                            sidebar.failed_offset = Some(0);
                            sidebar.error = true;
                            sidebar.project_failure = Some(std::rc::Rc::new(()));
                            cx.emit(SidebarEvent::ProjectListFailed);
                            cx.notify();
                        })
                        .ok();
                        break;
                    }
                };
                match refresh_list(&data, &this, cx).await {
                    Refresh::Applied => {
                        if this
                            .update(cx, |sidebar, cx| {
                                let changed = project.map_or_else(
                                    || sidebar.projects.iter().map(|item| item.id).collect(),
                                    |project| vec![project],
                                );
                                cx.emit(SidebarEvent::ProjectsChanged(changed));
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Refresh::Stale => break,
                    Refresh::Retry => {
                        // Leave the list in its visible error state; the user can retry.
                    }
                }
            }
        }));
    }
}

async fn refresh_list(
    data: &RuntimeHostData,
    this: &gpui::WeakEntity<Sidebar>,
    cx: &mut gpui::AsyncApp,
) -> Refresh {
    let Ok((target, first_page_in_flight)) = this.update(cx, |sidebar, cx| {
        let first_page_in_flight = sidebar.loading_offset == Some(0);
        let requested_count = sidebar
            .loading_offset
            .map_or(0, |offset| offset.saturating_add(PROJECT_PAGE_SIZE));
        drop(sidebar.page_task.take());
        sidebar.loading_offset = None;
        sidebar.refreshing = true;
        sidebar.loading = true;
        cx.notify();
        (
            sidebar
                .projects
                .len()
                .max(PROJECT_PAGE_SIZE)
                .max(requested_count),
            first_page_in_flight,
        )
    }) else {
        return Refresh::Stale;
    };
    let window = load_consistent_project_window(data, Some(target)).await;
    let applied = this.update(cx, |sidebar, cx| {
        sidebar.refreshing = false;
        sidebar.loading = false;
        let applied = window.is_ok();
        if let Ok(window) = window {
            let lifecycle_changed = lifecycle_changes(&sidebar.projects, &window.projects);
            if !lifecycle_changed.is_empty() {
                cx.emit(SidebarEvent::ProjectLifecycleChanged(lifecycle_changed));
            }
            sidebar.projects = window.projects;
            sidebar.next_offset = window.next_offset;
            if first_page_in_flight {
                cx.emit(SidebarEvent::ProjectListLoaded);
            }
        } else {
            cx.emit(SidebarEvent::ProjectListFailed);
        }
        sidebar.failed_offset = (!applied).then_some(0);
        sidebar.error = !applied;
        sidebar.project_failure = (!applied).then(|| std::rc::Rc::new(()));
        cx.notify();
        applied
    });
    match applied {
        Ok(true) => Refresh::Applied,
        Ok(false) => Refresh::Retry,
        Err(_) => Refresh::Stale,
    }
}

fn lifecycle_changes(
    previous: &[ProjectListItem],
    current: &[ProjectListItem],
) -> Vec<hull_core::ProjectId> {
    previous
        .iter()
        .filter_map(|old| {
            current
                .iter()
                .find(|new| new.id == old.id && new.archived_at != old.archived_at)
                .map(|new| new.id)
        })
        .collect()
}

pub(crate) async fn load_consistent_project_window(
    data: &RuntimeHostData,
    target_count: Option<usize>,
) -> Result<ProjectListWindow, ProjectLoadError> {
    for _ in 0..PROJECT_LIST_RELOAD_ATTEMPTS {
        let mut changes = data.subscribe_changes();
        let first = data.load_projects(0, PROJECT_PAGE_SIZE).await?;
        let mut projects = first.projects;
        let mut next_offset = first.next_offset;
        while next_offset.is_some() && target_count.is_none_or(|target| projects.len() < target) {
            let Some(offset) = next_offset else { break };
            let page = data.load_projects(offset, PROJECT_PAGE_SIZE).await?;
            if offset != projects.len() {
                break;
            }
            projects.extend(page.projects);
            next_offset = page.next_offset;
        }
        if target_count.is_some_and(|target| projects.len() < target && next_offset.is_some()) {
            continue;
        }
        let changed = loop {
            match changes.try_recv() {
                Ok(hull_runtime::RuntimeChange::Data { decision: None, .. }) => break true,
                Ok(
                    hull_runtime::RuntimeChange::Data {
                        decision: Some(_), ..
                    }
                    | hull_runtime::RuntimeChange::Run(_),
                ) => {}
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => break true,
                Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break false,
                Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                    return Err(ProjectLoadError::ExecutorStopped);
                }
            }
        };
        if !changed {
            return Ok(ProjectListWindow {
                projects,
                next_offset,
            });
        }
    }
    Err(ProjectLoadError::Busy)
}

#[cfg(test)]
mod tests;
