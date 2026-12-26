use super::PROJECT_PAGE_SIZE;
use crate::{runtime_data::RuntimeProjectData, sidebar::Sidebar, test_wait::RealCondition as _};
use gpui::AppContext as _;
use hull_core::ProjectId;
use hull_runtime::{ShutdownMode, open_project_free_host_runtime};

#[gpui::test]
async fn reloading_projects_replaces_an_in_flight_page_from_the_previous_host(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    crate::theme::prepare_test_app_context(test_cx);
    let (_previous_root, _previous_runtime, _previous_executor, previous) =
        crate::runtime_data::test_support::local_project_fixture();
    let (_root, _runtime, _executor, current) =
        crate::runtime_data::test_support::local_project_fixture();
    let (sidebar, window) = test_cx.add_window_view(|_, _| Sidebar::new(Vec::new()));
    use crate::runtime_data::test_support::occupy_read_slots;
    let previous_reads = occupy_read_slots(&previous, window).await;
    let current_reads = occupy_read_slots(&current, window).await;
    window
        .update(|_, cx| sidebar.update(cx, |sidebar, cx| sidebar.reload(previous.host_data(), cx)));
    window.run_until_parked();
    window.update(|_, cx| {
        sidebar.update(cx, |sidebar, cx| {
            assert!(sidebar.loading && sidebar.projects().is_empty());
            sidebar.reload(current.host_data(), cx);
        });
    });
    drop(current_reads);
    window
        .real_condition(
            &sidebar,
            "project list from the current host",
            |sidebar, _| {
                sidebar
                    .projects()
                    .iter()
                    .any(|project| project.id == current.project())
            },
        )
        .await;
    drop(previous_reads);
    window.run_until_parked();
    window.update(|_, cx| {
        let projects = sidebar.read(cx).projects();
        assert!(
            projects
                .iter()
                .any(|project| project.id == current.project())
        );
        assert!(
            projects
                .iter()
                .all(|project| project.id != previous.project())
        );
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
    std::fs::create_dir(root.path().join(selected.to_string())).unwrap();
    crate::runtime_data::test_support::seed_project_list(
        &root,
        // Newest first, so the last one seeded stays on the first page.
        (0..PROJECT_PAGE_SIZE)
            .map(|index| (ProjectId::new(), format!("Other project {index:03}")))
            .chain(std::iter::once((selected, "Selected project".to_owned()))),
    );
    let environment = executor.block_on(crate::runtime_data::test_support::test_shell_environment(
        root.path(),
    ));
    let runtime = executor
        .block_on(open_project_free_host_runtime(root.path(), environment))
        .expect("Runtime starts")
        .runtime;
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
            root.path().canonicalize().unwrap(),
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
