use super::PROJECT_PAGE_SIZE;
use crate::{runtime_data::RuntimeProjectData, sidebar::Sidebar};
use gpui::AppContext as _;
use hull_core::ProjectId;
use hull_runtime::{Runtime, ShutdownMode, Store};

fn runtime_with_projects(root: &std::path::Path, selected: ProjectId, others: usize) -> Runtime {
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
    window.update(|_, cx| sidebar.update(cx, |sidebar, cx| sidebar.reload(data.host_data(), cx)));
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
