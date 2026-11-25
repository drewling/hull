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
    /// Reads the first page again and keeps following the project list from there.
    pub(crate) fn reload(&mut self, data: RuntimeHostData, cx: &mut Context<Self>) {
        self.data = Some(data.clone());
        if self.event_task.is_none() {
            self.follow_changes(data, cx);
        }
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
                    Ok(hull_runtime::RuntimeChange::Data { project, .. }) => project,
                    Ok(hull_runtime::RuntimeChange::Run(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        this.update(cx, |sidebar, cx| {
                            sidebar.failed_offset = Some(0);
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
        cx.notify();
        applied
    });
    match applied {
        Ok(true) => Refresh::Applied,
        Ok(false) => Refresh::Retry,
        Err(_) => Refresh::Stale,
    }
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
                Ok(hull_runtime::RuntimeChange::Data { .. }) => break true,
                Ok(hull_runtime::RuntimeChange::Run(_)) => {}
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
mod tests {
    use super::PROJECT_PAGE_SIZE;
    use crate::{runtime_data::RuntimeProjectData, sidebar::Sidebar};
    use gpui::AppContext as _;
    use hull_core::ProjectId;
    use hull_runtime::{Runtime, ShutdownMode, Store};

    fn runtime_with_projects(
        root: &std::path::Path,
        selected: ProjectId,
        others: usize,
    ) -> Runtime {
        let store = Store::open(root.join("hull.sqlite")).expect("test Store opens");
        let selected_root = root.join(selected.as_uuid().to_string());
        store
            .create_project(selected, "Selected project", &selected_root)
            .expect("selected project is persisted");
        for index in 0..others {
            let project = ProjectId::new();
            let project_root = root.join(project.as_uuid().to_string());
            store
                .create_project(project, &format!("Other project {index:03}"), &project_root)
                .expect("fixture project is persisted");
        }
        Runtime::new(store, root.join("artifacts"), vec![], vec![]).expect("Runtime starts")
    }

    #[gpui::test]
    fn empty_project_sidebar_has_one_empty_state_and_a_named_add_control(
        test_cx: &mut gpui::TestAppContext,
    ) {
        use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
        use crate::decisions::InboxCountState;
        use crate::sidebar::{Active, SeatList, SidebarProps, WideFocus};
        crate::theme::prepare_test_app_context(test_cx);
        let (_sidebar, window) = test_cx.add_window_view(|_, cx| {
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
                appearance: None,
                increase_contrast: false,
                switcher_active: false,
            });
            sidebar
        });
        window.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            assert!(snapshots.iter().any(|item| {
                item.visible()
                    && item.role() == Some(gpui::Role::Label)
                    && item.label() == Some("No projects yet")
            }));
            assert!(
                !snapshots
                    .iter()
                    .any(|item| { item.visible() && item.label() == Some("No seats yet") }),
                "an empty project list should not repeat the seat-empty message"
            );
            assert!(snapshots.iter().any(|item| {
                item.role() == Some(gpui::Role::Button) && item.label() == Some("Add project")
            }));
        });
    }

    #[gpui::test]
    async fn change_during_initial_page_load_refreshes_without_a_timer(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        crate::theme::prepare_test_app_context(test_cx);
        let (_root, _store, runtime, executor, data) =
            crate::runtime_data::test_support::decision_runtime_fixture();
        let (sidebar, window) = test_cx.add_window_view(|_, _| Sidebar::new(Vec::new()));
        let held = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
        window
            .update(|_, cx| sidebar.update(cx, |sidebar, cx| sidebar.reload(data.host_data(), cx)));
        let added = ProjectId::new();
        executor
            .block_on(runtime.create_project(
                added,
                "Added while loading".to_owned(),
                std::env::temp_dir(),
            ))
            .expect("project is created");
        window
            .condition(&sidebar, |sidebar, _| sidebar.refreshing)
            .await;
        drop(held);
        window
            .condition(&sidebar, |sidebar, _| {
                !sidebar.loading && sidebar.projects().iter().any(|project| project.id == added)
            })
            .await;
        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .expect("Runtime drains");
    }

    #[gpui::test]
    async fn projects_created_and_renamed_elsewhere_refresh_the_paged_list(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        let root = tempfile::tempdir().expect("test data directory");
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("executor starts");
        let selected = ProjectId::new();
        let runtime = runtime_with_projects(root.path(), selected, PROJECT_PAGE_SIZE);
        let data = RuntimeProjectData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            selected,
            "Selected project",
        );
        let sidebar = test_cx.new(|_| Sidebar::new(Vec::new()));
        sidebar.update(test_cx, |sidebar, cx| sidebar.reload(data.host_data(), cx));
        test_cx
            .condition(&sidebar, |sidebar, _| {
                sidebar.projects().len() == PROJECT_PAGE_SIZE
            })
            .await;
        executor
            .block_on(runtime.create_project(
                ProjectId::new(),
                "Created elsewhere".to_owned(),
                std::env::temp_dir(),
            ))
            .expect("project is created outside the sidebar");
        executor
            .block_on(runtime.rename_project(selected, "Renamed elsewhere".to_owned()))
            .expect("project is renamed outside the sidebar");
        test_cx
            .condition(&sidebar, |sidebar, _| {
                sidebar
                    .projects()
                    .iter()
                    .any(|project| project.id == selected && project.name == "Renamed elsewhere")
            })
            .await;
        sidebar.read_with(test_cx, |sidebar, _| {
            assert_eq!(sidebar.projects().len(), PROJECT_PAGE_SIZE);
            assert_eq!(sidebar.next_offset, Some(PROJECT_PAGE_SIZE));
        });
        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .expect("Runtime drains");
    }
}
