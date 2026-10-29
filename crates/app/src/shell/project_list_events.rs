use super::AppShell;
use super::runtime_data::RuntimeHostData;
use crate::shell::runtime_data::ProjectLoadError;
use gpui::Context;
use hull_core::EventCursor;
use hull_runtime::ProjectListItem;

const PROJECT_PAGE_SIZE: usize = 500;
const PROJECT_LIST_RELOAD_ATTEMPTS: usize = 4;

struct ProjectListWindow {
    projects: Vec<ProjectListItem>,
    next_offset: Option<usize>,
}

enum RefreshStart {
    Started(usize),
    Wait,
}

impl AppShell {
    pub(super) fn refresh_inbox_count(&mut self, cx: &mut Context<Self>) {
        self.inbox_count_epoch = self.inbox_count_epoch.wrapping_add(1);
        let epoch = self.inbox_count_epoch;
        drop(self.inbox_count_task.take());
        self.inbox_count = crate::decisions::InboxCountState::Loading;
        let excluded_decisions = self.session_snoozed_decisions.clone();
        let Some(data) = self.host_runtime_data() else {
            self.inbox_count = crate::decisions::InboxCountState::Failed;
            cx.notify();
            return;
        };

        let task = cx.spawn(async move |this, cx| {
            let result = match load_consistent_project_window(&data, None, EventCursor::ZERO).await
            {
                Ok(window) => Some(
                    data.load_inbox_count_excluding(
                        super::inbox_count_project_ids(&window.projects),
                        excluded_decisions,
                    )
                    .await
                    .result,
                ),
                Err(_) => None,
            };
            let _ = this.update(cx, |shell, cx| {
                if shell.inbox_count_epoch != epoch {
                    return;
                }
                drop(shell.inbox_count_task.take());
                shell.inbox_count = match result {
                    Some(Ok(count)) => crate::decisions::InboxCountState::Ready(count),
                    Some(Err(_)) | None => crate::decisions::InboxCountState::Failed,
                };
                cx.notify();
            });
        });
        self.inbox_count_task = Some(task);
        cx.notify();
    }

    pub(super) fn start_project_list_event_consumer(
        &mut self,
        data: RuntimeHostData,
        cursor: EventCursor,
        cx: &mut Context<Self>,
    ) {
        if self.project_list_event_task.is_some() {
            return;
        }
        self.project_list_event_task = Some(cx.spawn(async move |this, cx| {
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
                    let inbox_projects = page
                        .changed_decision_projects
                        .iter()
                        .chain(page.changed_seat_name_projects.iter())
                        .chain(page.changed_projects.iter())
                        .copied()
                        .collect::<std::collections::HashSet<_>>()
                        .into_iter()
                        .collect::<Vec<_>>();
                    let mut inbox_projects = inbox_projects;
                    inbox_projects.sort_unstable();
                    if page.changed_projects.is_empty() && inbox_projects.is_empty() {
                        if !subscription.acknowledge(page.next_cursor) {
                            break;
                        }
                        cursor = page.next_cursor;
                        continue;
                    }

                    let project_list_result = if page.changed_projects.is_empty() {
                        RefreshResult::Applied
                    } else {
                        refresh_project_list_after_page(&data, &this, cx, page.next_cursor).await
                    };
                    let inbox_result = if inbox_projects.is_empty() {
                        RefreshResult::Applied
                    } else if matches!(project_list_result, RefreshResult::Retry) {
                        // A membership refresh failed, so the existing sidebar IDs are
                        // not a trustworthy basis for the global Inbox count.
                        RefreshResult::Retry
                    } else {
                        refresh_inbox_after_page(
                            &data,
                            &this,
                            cx,
                            &inbox_projects,
                            page.next_cursor,
                        )
                        .await
                    };
                    match (project_list_result, inbox_result) {
                        (RefreshResult::Applied, RefreshResult::Applied) => {
                            if !subscription.acknowledge(page.next_cursor) {
                                break;
                            }
                            cursor = page.next_cursor;
                        }
                        (RefreshResult::Stale, _) | (_, RefreshResult::Stale) => break 'consumer,
                        _ => {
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

#[derive(Clone, Copy)]
enum RefreshResult {
    Applied,
    Retry,
    Stale,
}

async fn refresh_project_list_after_page(
    data: &RuntimeHostData,
    this: &gpui::WeakEntity<AppShell>,
    cx: &mut gpui::AsyncApp,
    required_cursor: EventCursor,
) -> RefreshResult {
    let target = loop {
        match this.update(cx, |shell, _| {
            if shell.project_list_task.is_none() && !shell.project_list_refreshing {
                shell.project_list_refreshing = true;
                shell.project_list_loading = true;
                shell.inbox_count_epoch = shell.inbox_count_epoch.wrapping_add(1);
                shell.inbox_count = crate::decisions::InboxCountState::Loading;
                RefreshStart::Started(shell.project_items.len().max(PROJECT_PAGE_SIZE))
            } else {
                RefreshStart::Wait
            }
        }) {
            Ok(RefreshStart::Started(target)) => break target,
            Err(_) => return RefreshResult::Stale,
            Ok(RefreshStart::Wait) => {
                if data.wait_for_project_event_retry().await.is_err() {
                    return RefreshResult::Stale;
                }
            }
        }
    };

    let window = load_consistent_project_window(data, Some(target), required_cursor).await;
    match this.update(cx, |shell, cx| {
        shell.project_list_refreshing = false;
        shell.project_list_loading = false;
        if let Ok(window) = window {
            shell.project_items = window.projects;
            shell.project_list_next_offset = window.next_offset;
            shell.project_list_error = false;
            cx.notify();
            RefreshResult::Applied
        } else {
            shell.project_list_error = true;
            shell.inbox_count = crate::decisions::InboxCountState::Failed;
            cx.notify();
            RefreshResult::Retry
        }
    }) {
        Ok(result) => result,
        Err(_) => RefreshResult::Stale,
    }
}

async fn refresh_inbox_after_page(
    data: &RuntimeHostData,
    this: &gpui::WeakEntity<AppShell>,
    cx: &mut gpui::AsyncApp,
    changed_projects: &[hull_core::ProjectId],
    required_cursor: EventCursor,
) -> RefreshResult {
    let Ok((epoch, inbox_refresh, excluded_decisions)) = this.update(cx, |shell, cx| {
        shell.inbox_count_epoch = shell.inbox_count_epoch.wrapping_add(1);
        let epoch = shell.inbox_count_epoch;
        shell.inbox_count = crate::decisions::InboxCountState::Loading;
        let excluded_decisions = shell.session_snoozed_decisions.clone();
        let inbox_refresh = shell.inbox.as_ref().map(|inbox| {
            inbox.update(cx, |inbox, cx| {
                inbox.refresh_external_projects(changed_projects, cx)
            })
        });
        (epoch, inbox_refresh, excluded_decisions)
    }) else {
        return RefreshResult::Stale;
    };

    let projects =
        if let Ok(window) = load_consistent_project_window(data, None, required_cursor).await {
            super::inbox_count_project_ids(&window.projects)
        } else {
            let _ = this.update(cx, |shell, cx| {
                if shell.inbox_count_epoch == epoch {
                    shell.inbox_count = crate::decisions::InboxCountState::Failed;
                    cx.notify();
                }
            });
            return RefreshResult::Retry;
        };
    let count = data
        .load_inbox_count_excluding(projects, excluded_decisions)
        .await;
    let view_succeeded = match inbox_refresh {
        Some(refresh) => refresh.await.unwrap_or(false),
        None => true,
    };
    let ready_count = count.result.ok().filter(|_| view_succeeded);
    let applied = this.update(cx, |shell, cx| {
        if shell.inbox_count_epoch != epoch {
            return false;
        }
        shell.inbox_count = match ready_count {
            Some(count) => crate::decisions::InboxCountState::Ready(count),
            None => crate::decisions::InboxCountState::Failed,
        };
        cx.notify();
        true
    });
    match applied {
        Err(_) => return RefreshResult::Stale,
        Ok(false) => return RefreshResult::Retry,
        Ok(true) => {}
    }

    if ready_count.is_some() {
        RefreshResult::Applied
    } else {
        RefreshResult::Retry
    }
}

async fn load_consistent_project_window(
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
    use super::super::AppShell;
    use super::PROJECT_PAGE_SIZE;
    use crate::{
        fixtures::{AppScreen, fixture_snapshot},
        launch::AppLaunch,
        shell::{AppDestination, runtime_data::RuntimeProjectData},
    };
    use gpui::{AppContext as _, IntoElement, ParentElement, Render, Styled};
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode, Store};
    use std::time::{Duration, Instant};

    struct ProjectListHarness {
        shell: gpui::Entity<AppShell>,
    }

    impl Render for ProjectListHarness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            gpui::div().size_full().child(self.shell.clone())
        }
    }

    fn seed_paginated_runtime(root: &std::path::Path, selected_project: ProjectId) -> Runtime {
        let store = Store::open(root.join("hull.sqlite")).expect("test Store opens");
        store
            .create_project(CommandId::new(), selected_project, "Selected project")
            .expect("selected project is persisted");
        for index in 0..PROJECT_PAGE_SIZE {
            store
                .create_project(
                    CommandId::new(),
                    ProjectId::new(),
                    &format!("Other project {index:03}"),
                )
                .expect("sidebar pagination fixture project is persisted");
        }
        Runtime::new(store, root.join("artifacts"), vec![], vec![]).expect("Runtime starts")
    }

    fn wait_for_project_name(
        executor: &tokio::runtime::Runtime,
        window: &mut gpui::VisualTestContext,
        harness: &gpui::Entity<ProjectListHarness>,
        project_id: ProjectId,
        expected_name: &str,
    ) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            executor.block_on(async {
                tokio::time::sleep(Duration::from_millis(10)).await;
            });
            window.run_until_parked();
            let refreshed = window.update(|_, cx| {
                let shell = harness.read(cx).shell.read(cx);
                shell
                    .project_items
                    .iter()
                    .any(|project| project.id == project_id && project.name == expected_name)
            });
            if refreshed {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "sidebar did not apply the external project-list change"
            );
        }
    }

    #[gpui::test]
    fn external_project_creation_refreshes_visible_sidebar_without_changing_selection(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let root = tempfile::tempdir().expect("test data directory");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Runtime executor starts");
        let selected_project = ProjectId::new();
        let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
        store
            .create_project(CommandId::new(), selected_project, "Selected project")
            .expect("selected project is persisted");
        let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![])
            .expect("Runtime starts");
        let data = RuntimeProjectData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            selected_project,
            "Selected project",
        );
        let initial = executor
            .block_on(runtime.project_list_snapshot(0, super::PROJECT_PAGE_SIZE))
            .expect("initial sidebar snapshot loads");
        let initial_cursor = initial.cursor;
        let (harness, window) = test_cx.add_window_view(|window, cx| {
            let shell = cx.new(|cx| {
                AppShell::new(
                    window,
                    cx,
                    AppLaunch {
                        data_dir: None,
                        fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                        capture_decision: None,
                        capture_answered: false,
                        capture_retry_proposal: false,
                        provider_usage_fixture: None,
                    },
                )
            });
            shell.update(cx, |shell, cx| {
                shell.runtime_data = Some(data.clone());
                shell.destination = AppDestination::ProjectHome;
                shell.project_items = initial.page.projects.clone();
                shell.project_list_next_offset = initial.page.next_offset;
                shell.start_project_list_event_consumer(data.host_data(), initial_cursor, cx);
            });
            ProjectListHarness { shell }
        });

        let created_project = ProjectId::new();
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project: created_project,
                name: "Created elsewhere".to_owned(),
                root: None,
            }))
            .expect("a new project is persisted outside AppShell");
        wait_for_project_name(
            &executor,
            window,
            &harness,
            created_project,
            "Created elsewhere",
        );

        window.update(|_, cx| {
            let shell = harness.read(cx).shell.read(cx);
            assert_eq!(
                shell.runtime_data.as_ref().map(RuntimeProjectData::project),
                Some(selected_project),
                "refreshing the global sidebar must not change the selected project"
            );
            assert!(shell.destination == AppDestination::ProjectHome);
            assert!(shell.project_items.iter().any(|project| {
                project.id == created_project && project.name == "Created elsewhere"
            }));
            assert_eq!(shell.project_items.len(), 2);
            assert_eq!(shell.project_list_next_offset, None);
        });
        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .unwrap();
    }

    #[gpui::test]
    fn external_project_rename_refreshes_paginated_sidebar_without_changing_selection(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let root = tempfile::tempdir().expect("test data directory");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Runtime executor starts");
        let selected_project = ProjectId::new();
        let runtime = seed_paginated_runtime(root.path(), selected_project);
        let data = RuntimeProjectData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            selected_project,
            "Selected project",
        );
        let initial = executor
            .block_on(runtime.project_list_snapshot(0, super::PROJECT_PAGE_SIZE))
            .expect("initial sidebar snapshot loads");
        let initial_cursor = initial.cursor;
        let (harness, window) = test_cx.add_window_view(|window, cx| {
            let shell = cx.new(|cx| {
                AppShell::new(
                    window,
                    cx,
                    AppLaunch {
                        data_dir: None,
                        fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                        capture_decision: None,
                        capture_answered: false,
                        capture_retry_proposal: false,
                        provider_usage_fixture: None,
                    },
                )
            });
            shell.update(cx, |shell, cx| {
                shell.runtime_data = Some(data.clone());
                shell.destination = AppDestination::ProjectHome;
                shell.project_items = initial.page.projects.clone();
                shell.project_list_next_offset = initial.page.next_offset;
                shell.start_project_list_event_consumer(data.host_data(), initial_cursor, cx);
            });
            ProjectListHarness { shell }
        });

        executor
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project: ProjectId::new(),
                name: "Created elsewhere".to_owned(),
                root: None,
            }))
            .expect("an additional project is persisted after the loaded page");
        executor
            .block_on(runtime.submit(RuntimeCommand::RenameProject {
                command_id: CommandId::new(),
                project: selected_project,
                name: "Renamed elsewhere".to_owned(),
            }))
            .expect("selected project is renamed outside AppShell");

        wait_for_project_name(
            &executor,
            window,
            &harness,
            selected_project,
            "Renamed elsewhere",
        );

        window.update(|_, cx| {
            let shell = harness.read(cx).shell.read(cx);
            assert_eq!(
                shell.runtime_data.as_ref().map(RuntimeProjectData::project),
                Some(selected_project),
                "refreshing the global sidebar must not change the selected project"
            );
            assert!(shell.destination == AppDestination::ProjectHome);
            assert_eq!(shell.project_items.len(), PROJECT_PAGE_SIZE);
            assert_eq!(shell.project_list_next_offset, Some(PROJECT_PAGE_SIZE));
        });
        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .unwrap();
    }
}
