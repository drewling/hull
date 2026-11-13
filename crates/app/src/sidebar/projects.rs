use gpui::Context;
use hull_core::ProjectListItem;
use hull_core::{EventCursor, ProjectId};

use super::{Sidebar, SidebarEvent};
use crate::runtime_data::{ProjectListSnapshotLoadOutcome, ProjectLoadError, RuntimeHostData};

pub(crate) const PROJECT_PAGE_SIZE: usize = if cfg!(test) { 2 } else { 500 };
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
        self.data = Some(data);
        self.request_page(0, cx);
    }

    pub(super) fn load_more(&mut self, cx: &mut Context<Self>) {
        if let Some(offset) = self.next_offset {
            self.request_page(offset, cx);
        }
    }

    pub(super) fn retry(&mut self, cx: &mut Context<Self>) {
        if self.next_offset.is_some() && !self.projects.is_empty() {
            self.load_more(cx);
        } else {
            self.request_page(0, cx);
        }
    }

    fn request_page(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.page_task.is_some() || self.refreshing {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.loading = true;
        self.error = false;
        self.page_task = Some(cx.spawn(async move |this, cx| {
            let outcome = data
                .load_project_list_snapshot(offset, PROJECT_PAGE_SIZE)
                .await;
            // The view or window may already be closed.
            this.update(cx, |sidebar, cx| sidebar.finish_page(outcome, cx))
                .ok();
        }));
        cx.notify();
    }

    fn finish_page(&mut self, outcome: ProjectListSnapshotLoadOutcome, cx: &mut Context<Self>) {
        self.loading = false;
        drop(self.page_task.take());
        match outcome.result {
            Ok(snapshot) => {
                let first_page = outcome.offset == 0;
                let page = snapshot.page;
                if first_page {
                    self.projects = page.projects;
                } else if outcome.offset == self.projects.len() {
                    self.projects.extend(page.projects);
                }
                self.next_offset = page.next_offset;
                self.error = false;
                if first_page {
                    cx.emit(SidebarEvent::ProjectListLoaded);
                    if self.event_task.is_none()
                        && let Some(data) = self.data.clone()
                    {
                        self.follow_changes(data, snapshot.cursor, cx);
                    }
                }
            }
            Err(_) => {
                self.error = true;
                cx.emit(SidebarEvent::ProjectListFailed);
            }
        }
        cx.notify();
    }

    fn follow_changes(
        &mut self,
        data: RuntimeHostData,
        cursor: EventCursor,
        cx: &mut Context<Self>,
    ) {
        self.event_task = Some(cx.spawn(async move |this, cx| {
            let mut cursor = cursor;
            'consumer: loop {
                let Ok(mut subscription) = data.subscribe_project_list_events(cursor) else {
                    if data.wait_for_project_event_retry().await.is_err() {
                        break 'consumer;
                    }
                    continue 'consumer;
                };
                loop {
                    let Ok((next_subscription, page)) =
                        data.next_project_list_event_page(subscription).await
                    else {
                        if data.wait_for_project_event_retry().await.is_err() {
                            break 'consumer;
                        }
                        break;
                    };
                    subscription = next_subscription;
                    let mut changed = page
                        .changed_decision_projects
                        .iter()
                        .chain(page.changed_seat_name_projects.iter())
                        .chain(page.changed_projects.iter())
                        .copied()
                        .collect::<std::collections::HashSet<_>>()
                        .into_iter()
                        .collect::<Vec<ProjectId>>();
                    changed.sort_unstable();
                    let refresh = if page.changed_projects.is_empty() {
                        Refresh::Applied
                    } else {
                        refresh_list(&data, &this, cx, page.next_cursor).await
                    };
                    match refresh {
                        Refresh::Applied => {
                            if !changed.is_empty()
                                && this
                                    .update(cx, |_, cx| {
                                        cx.emit(SidebarEvent::ProjectsChanged(changed))
                                    })
                                    .is_err()
                            {
                                break 'consumer;
                            }
                            if !subscription.acknowledge(page.next_cursor) {
                                break;
                            }
                            cursor = page.next_cursor;
                        }
                        Refresh::Stale => break 'consumer,
                        Refresh::Retry => {
                            if data.wait_for_project_event_retry().await.is_err() {
                                break 'consumer;
                            }
                        }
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
    required_cursor: EventCursor,
) -> Refresh {
    let target = loop {
        let started = this.update(cx, |sidebar, _| {
            if sidebar.page_task.is_none() && !sidebar.refreshing {
                sidebar.refreshing = true;
                sidebar.loading = true;
                Some(sidebar.projects.len().max(PROJECT_PAGE_SIZE))
            } else {
                None
            }
        });
        match started {
            Ok(Some(target)) => break target,
            Err(_) => return Refresh::Stale,
            Ok(None) => {
                if data.wait_for_project_event_retry().await.is_err() {
                    return Refresh::Stale;
                }
            }
        }
    };
    let window = load_consistent_project_window(data, Some(target), required_cursor).await;
    let applied = this.update(cx, |sidebar, cx| {
        sidebar.refreshing = false;
        sidebar.loading = false;
        let applied = window.is_ok();
        if let Ok(window) = window {
            sidebar.projects = window.projects;
            sidebar.next_offset = window.next_offset;
        } else {
            cx.emit(SidebarEvent::ProjectListFailed);
        }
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
    required_cursor: EventCursor,
) -> Result<ProjectListWindow, ProjectLoadError> {
    for _ in 0..PROJECT_LIST_RELOAD_ATTEMPTS {
        let first = data.load_project_list_snapshot(0, PROJECT_PAGE_SIZE).await;
        let first = first.result?;
        if first.cursor < required_cursor {
            continue;
        }
        let first_cursor = first.cursor;
        let mut last_cursor = first_cursor;
        let mut projects = first.page.projects;
        let mut next_offset = first.page.next_offset;

        while next_offset.is_some() && target_count.is_none_or(|target| projects.len() < target) {
            let Some(offset) = next_offset else {
                break;
            };
            let page = data
                .load_project_list_snapshot(offset, PROJECT_PAGE_SIZE)
                .await
                .result?;
            if page.cursor < required_cursor || offset != projects.len() {
                break;
            }
            last_cursor = page.cursor;
            projects.extend(page.page.projects);
            next_offset = page.page.next_offset;
        }
        if target_count.is_some_and(|target| projects.len() < target && next_offset.is_some()) {
            continue;
        }

        let mut scan_cursor = first_cursor;
        let mut changed_during_load = false;
        while scan_cursor < last_cursor {
            let page = data.project_list_changes_after(scan_cursor).await?;
            let high_water = page.high_water;
            if !page.changed_projects.is_empty() {
                changed_during_load = true;
                break;
            }
            if page.next_cursor <= scan_cursor {
                changed_during_load = true;
                break;
            }
            scan_cursor = page.next_cursor;
            let mut page = page;
            while page.has_more && scan_cursor < last_cursor {
                page = data
                    .project_list_changes_through(scan_cursor, high_water)
                    .await?;
                if !page.changed_projects.is_empty() || page.next_cursor <= scan_cursor {
                    changed_during_load = true;
                    break;
                }
                scan_cursor = page.next_cursor;
            }
            if changed_during_load {
                break;
            }
        }
        if !changed_during_load {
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
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::{Runtime, ShutdownMode, Store};

    fn runtime_with_projects(
        root: &std::path::Path,
        selected: ProjectId,
        others: usize,
    ) -> Runtime {
        let store = Store::open(root.join("hull.sqlite")).expect("test Store opens");
        let selected_root = root.join(selected.as_uuid().to_string());
        std::fs::create_dir_all(&selected_root).expect("selected project root exists");
        store
            .create_project(
                CommandId::new(),
                selected,
                "Selected project",
                &selected_root,
            )
            .expect("selected project is persisted");
        for index in 0..others {
            let project = ProjectId::new();
            let project_root = root.join(project.as_uuid().to_string());
            std::fs::create_dir_all(&project_root).expect("fixture project root exists");
            store
                .create_project(
                    CommandId::new(),
                    project,
                    &format!("Other project {index:03}"),
                    &project_root,
                )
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
                CommandId::new(),
                ProjectId::new(),
                "Created elsewhere".to_owned(),
                std::env::temp_dir(),
            ))
            .expect("project is created outside the sidebar");
        executor
            .block_on(runtime.rename_project(
                CommandId::new(),
                selected,
                "Renamed elsewhere".to_owned(),
            ))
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
