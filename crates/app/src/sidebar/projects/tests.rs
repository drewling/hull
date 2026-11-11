use super::PROJECT_PAGE_SIZE;
use crate::{runtime_data::RuntimeProjectData, sidebar::Sidebar};
use gpui::AppContext as _;
use hull_core::{CommandId, ProjectId};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode, Store};
use std::time::{Duration, Instant};

fn runtime_with_projects(root: &std::path::Path, selected: ProjectId, others: usize) -> Runtime {
    let store = Store::open(root.join("hull.sqlite")).expect("test Store opens");
    store
        .create_project(
            CommandId::new(),
            selected,
            "Selected project",
            std::path::Path::new("/project"),
        )
        .expect("selected project is persisted");
    for index in 0..others {
        store
            .create_project(
                CommandId::new(),
                ProjectId::new(),
                &format!("Other project {index:03}"),
                std::path::Path::new("/project"),
            )
            .expect("fixture project is persisted");
    }
    Runtime::new(store, root.join("artifacts"), vec![], vec![]).expect("Runtime starts")
}

fn wait_until(
    executor: &tokio::runtime::Runtime,
    test_cx: &mut gpui::TestAppContext,
    mut done: impl FnMut(&mut gpui::TestAppContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done(test_cx) {
        executor.block_on(async { tokio::time::sleep(Duration::from_millis(10)).await });
        test_cx.run_until_parked();
        assert!(
            Instant::now() < deadline,
            "sidebar did not apply the change in 5 seconds"
        );
    }
}

#[gpui::test]
fn projects_created_and_renamed_elsewhere_refresh_the_paged_list(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_current_thread()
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
    wait_until(&executor, test_cx, |cx| {
        sidebar.read_with(cx, |sidebar, _| {
            sidebar.projects().len() == PROJECT_PAGE_SIZE
        })
    });
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: ProjectId::new(),
            name: "Created elsewhere".to_owned(),
            root: std::env::temp_dir(),
        }))
        .expect("project is created outside the sidebar");
    executor
        .block_on(runtime.submit(RuntimeCommand::RenameProject {
            command_id: CommandId::new(),
            project: selected,
            name: "Renamed elsewhere".to_owned(),
        }))
        .expect("project is renamed outside the sidebar");
    wait_until(&executor, test_cx, |cx| {
        sidebar.read_with(cx, |sidebar, _| {
            sidebar
                .projects()
                .iter()
                .any(|project| project.id == selected && project.name == "Renamed elsewhere")
        })
    });
    sidebar.read_with(test_cx, |sidebar, _| {
        assert_eq!(sidebar.projects().len(), PROJECT_PAGE_SIZE);
        assert_eq!(sidebar.next_offset, Some(PROJECT_PAGE_SIZE));
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains");
}
