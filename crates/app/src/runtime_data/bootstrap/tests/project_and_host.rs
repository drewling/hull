use super::*;

#[test]
fn start_selects_its_auto_created_seat_after_roster_refresh() {
    let fixture = ComposerStartFixture::new();
    let authored = "Say only: Started reply";

    fixture.executor.block_on(async {
        let mut started = fixture
            .data
            .start_work_with_progress(fixture.plan(authored), None)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("provider received the started run");
        assert!(
            fixture
                .requested_text()
                .is_some_and(|request| request.contains(authored)),
            "the provider request includes the authored instruction alongside system guidance"
        );
        let mut competing_plan = fixture.plan("A second prompt");
        competing_plan.create.task = TaskId::new();
        competing_plan.explicit_seat = Some(fixture.owner);
        let competing_start = fixture
            .data
            .start_work_with_progress(competing_plan, None)
            .await;
        assert!(matches!(
            competing_start,
            Err(error) if error.to_string().contains("A seat could not be prepared")
        ));
        let active = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .unwrap();
        assert!(matches!(
            active.seats[0].current_run,
            Ok(Some(run)) if run == started.run
        ));
        let super::super::RunProvisionalEvent::Delta(output) =
            tokio::time::timeout(Duration::from_secs(5), started.provisional.recv())
                .await
                .expect("provisional output arrives")
                .unwrap()
        else {
            panic!("expected direct run output");
        };
        assert_eq!(output.run, started.run);
        fixture.provider_release.notify_one();
        started.completion.await.unwrap().unwrap();

        let transcript = fixture
            .runtime
            .transcript_content_page(Some(fixture.project), started.run, None, 10, 16_384)
            .await
            .unwrap();
        assert!(transcript.blocks.iter().any(|block| matches!(
            block.message.content(),
            [ContentBlock::Text { text }] if text == "Started reply"
        )));
        let completed = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .unwrap();
        assert!(matches!(completed.seats[0].current_run, Ok(None)));
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
    drop(fixture.data);
    drop(fixture.runtime);
    drop(fixture.executor);
}

#[test]
fn project_adapter_lists_creates_and_rebinds_without_another_host() {
    let root = std::env::temp_dir().join(format!("hull-project-list-{}", Uuid::now_v7()));
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).expect("workspace folder exists");
    let commands = workspace.join(".agents/commands");
    fs::create_dir_all(&commands).expect("command folder exists");
    let command_name = format!("project-scope-{}", Uuid::now_v7());
    fs::write(
        commands.join(format!("{command_name}.md")),
        "Review $ARGUMENTS",
    )
    .expect("project command exists");
    let mut host = crate::runtime_data::test_support::start_test_host(root.clone())
        .expect("runtime host starts");
    let data = host.data();
    let initial = block_on_without_tokio(data.load_projects(0, 10))
        .unwrap()
        .projects;
    assert_eq!(initial.len(), 0);
    assert!(host.selected_project_data().is_none());
    assert!(!root.join("project-id").exists());

    let project = ProjectId::new();
    let project_root = workspace.clone();
    block_on_without_tokio(data.submit_project_command(move |runtime| async move {
        runtime
            .create_project(project, "Selected workspace".into(), project_root)
            .await
    }))
    .expect("project creation succeeds");
    let projects = block_on_without_tokio(data.load_projects(0, 10))
        .unwrap()
        .projects;
    let selected_item = projects.iter().find(|item| item.id == project).unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(selected_item.root, fs::canonicalize(&workspace).unwrap());

    let selected = data.for_project(project, selected_item.name.clone());
    assert_eq!(selected.project(), project);
    assert_eq!(selected.project_name(), "Selected workspace");
    let selected_registry = block_on_without_tokio(selected.discover_commands())
        .expect("selected project commands load");
    assert_eq!(
        selected_registry.project_root(),
        Some(fs::canonicalize(&workspace).unwrap().as_path())
    );
    assert!(
        selected_registry
            .entries()
            .iter()
            .any(|entry| entry.name == command_name)
    );
    let selection = ProjectSelection::new(project, CommandId::new());
    let loaded = block_on_without_tokio(selected.load_project(selection));
    let seats = loaded
        .result
        .expect("project loads and provisions its lead")
        .seats;
    assert_eq!(seats.len(), 1);
    assert_eq!(seats[0].display_name, "Lead");

    drop(selected);
    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).expect("database is closed before cleanup");
}

#[test]
fn empty_host_exposes_shared_hull_seat_without_creating_a_project() {
    let root = tempfile::tempdir().expect("isolated host directory");
    let mut host = crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
        .expect("empty host starts");
    let data = host.data();
    let target = crate::seat_view::SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    assert!(host.selected_project_data().is_none());
    assert!(
        block_on_without_tokio(data.load_projects(0, 10))
            .unwrap()
            .projects
            .is_empty()
    );
    assert!(
        block_on_without_tokio(data.load_seat_transcript_runs(target))
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        block_on_without_tokio(data.seat_run_state(target)),
        Ok(None)
    ));
    assert!(!root.path().join("project-id").exists());
    drop(data);
    host.shutdown_and_join();
}

#[test]
fn malformed_legacy_mcp_does_not_block_host_or_project_but_import_fails() {
    let root = tempfile::tempdir().expect("isolated host directory");
    let mut first = crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
        .expect("host starts");
    let project = super::super::test_support::create_host_project(&first).project();
    fs::write(root.path().join("test-project/.mcp.json"), "{").unwrap();
    first.shutdown_and_join();
    drop(first);

    let mut host = crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
        .expect("bad project MCP cannot block host startup");
    let selected = host
        .selected_project_data()
        .expect("saved project selection remains available");
    assert_eq!(selected.project(), project);
    assert!(
        block_on_without_tokio(selected.ensure_project_context()).is_ok(),
        "legacy MCP is not read during project entry"
    );
    assert!(
        block_on_without_tokio(
            host.data()
                .submit_project_command(|runtime| async move { runtime.host_mcp_servers().await })
        )
        .unwrap()
        .is_empty(),
        "legacy MCP is not registered automatically"
    );
    assert!(
        block_on_without_tokio(
            host.data()
                .submit_project_command(move |runtime| async move {
                    runtime.preview_project_mcp_import(project).await
                })
        )
        .is_err(),
        "explicit import preview rejects malformed legacy configuration"
    );
    assert_eq!(
        fs::read(root.path().join("test-project/.mcp.json")).unwrap(),
        b"{"
    );
    let outcome = block_on_without_tokio(
        selected.load_project_home(ProjectSelection::new(project, CommandId::new())),
    );
    assert!(outcome.roster.is_ok(), "Project Home remains readable");
    assert_eq!(outcome.recovery_issue, None);

    let target = crate::seat_view::SeatViewTarget {
        project: None,
        seat: host.data().hull_seat_id(),
    };
    assert!(block_on_without_tokio(host.data().load_seat_transcript_runs(target)).is_ok());
    drop(selected);
    host.shutdown_and_join();
}
