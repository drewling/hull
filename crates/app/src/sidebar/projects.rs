use gpui::Context;
use hull_core::ProjectListItem;

use super::{Sidebar, SidebarEvent};
use crate::runtime_data::{ProjectLoadError, RuntimeHostData};

pub(crate) const PROJECT_PAGE_SIZE: usize = 500;
const PROJECT_LIST_RELOAD_ATTEMPTS: usize = 4;

enum Refresh {
    Applied,
    Retry,
    Stale,
}

impl Sidebar {
    /// Reads the project list again and keeps following it from there.
    pub(crate) fn reload(&mut self, data: RuntimeHostData, cx: &mut Context<Self>) {
        // An earlier read or refresh may still be reading from the previous host.
        drop(self.load_task.take());
        drop(self.event_task.take());
        self.refreshing = false;
        self.data = Some(data.clone());
        self.follow_usage(data.clone(), cx);
        self.follow_changes(data, cx);
        self.load(cx);
    }

    pub(super) fn load(&mut self, cx: &mut Context<Self>) {
        if self.load_task.is_some() || self.refreshing {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.loading = true;
        self.error = false;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = load_consistent_project_window(&data).await;
            // The view or window may already be closed.
            this.update(cx, |sidebar, cx| sidebar.finish_load(result, true, cx))
                .ok();
        }));
        cx.notify();
    }

    fn finish_load(
        &mut self,
        result: Result<Vec<ProjectListItem>, ProjectLoadError>,
        announce: bool,
        cx: &mut Context<Self>,
    ) {
        self.loading = false;
        self.refreshing = false;
        drop(self.load_task.take());
        self.error = result.is_err();
        match result {
            Ok(projects) => {
                let changed = lifecycle_changes(&self.projects, &projects);
                if !changed.is_empty() {
                    cx.emit(SidebarEvent::ProjectLifecycleChanged(changed));
                }
                self.projects = projects;
                if announce {
                    cx.emit(SidebarEvent::ProjectListLoaded);
                }
            }
            Err(_) => cx.emit(SidebarEvent::ProjectListFailed),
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
                    Ok(hull_runtime::RuntimeChange::Run(change))
                        if change.project.is_some() && change.state.is_some() =>
                    {
                        if matches!(refresh_list(&data, &this, cx).await, Refresh::Stale) {
                            break;
                        }
                        continue;
                    }
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        this.update(cx, |sidebar, cx| {
                            sidebar.error = true;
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
    let Ok(first_load_in_flight) = this.update(cx, |sidebar, cx| {
        let first_load_in_flight = sidebar.load_task.take().is_some();
        sidebar.refreshing = true;
        sidebar.loading = true;
        cx.notify();
        first_load_in_flight
    }) else {
        return Refresh::Stale;
    };
    let window = load_consistent_project_window(data).await;
    let applied = this.update(cx, |sidebar, cx| {
        let applied = window.is_ok();
        sidebar.finish_load(window, first_load_in_flight, cx);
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

/// Every project, read again if the list changed while its pages were being read.
pub(crate) async fn load_consistent_project_window(
    data: &RuntimeHostData,
) -> Result<Vec<ProjectListItem>, ProjectLoadError> {
    for _ in 0..PROJECT_LIST_RELOAD_ATTEMPTS {
        let mut changes = data.subscribe_changes();
        let mut projects = Vec::new();
        let mut next_offset = Some(0);
        while let Some(offset) = next_offset {
            let page = data.load_projects(offset, PROJECT_PAGE_SIZE).await?;
            projects.extend(page.projects);
            next_offset = page.next_offset;
        }
        let changed = loop {
            match changes.try_recv() {
                // Only an unscoped change can add, rename or archive a project. Running seats
                // send project-scoped changes constantly, and those must not abort this read.
                Ok(hull_runtime::RuntimeChange::Data {
                    project: None,
                    decision: None,
                }) => break true,
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => break true,
                Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break false,
                Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                    return Err(ProjectLoadError::ExecutorStopped);
                }
            }
        };
        if !changed {
            return Ok(projects);
        }
    }
    Err(ProjectLoadError::Busy)
}

#[cfg(test)]
mod tests;
