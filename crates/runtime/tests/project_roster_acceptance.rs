use hull_core::{CommandId, ProjectId, SeatId};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

fn canonical_root(path: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    path.map(std::fs::canonicalize).transpose().unwrap()
}

#[tokio::test]
async fn public_runtime_creates_and_reads_project_roster_across_reopen_and_replay() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let create_project = CommandId::new();
    let create_seat = CommandId::new();

    let runtime = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let project_receipt = runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: create_project,
            project,
            name: "Runtime project".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    let seat_receipt = runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: create_seat,
            project,
            seat,
            name: "Runtime seat".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    let before_restart = runtime.project_roster(project, 10).await.unwrap();
    assert_eq!(before_restart.project.name, "Runtime project");
    assert_eq!(before_restart.seats.len(), 1);
    assert_eq!(before_restart.seats[0].id, seat);
    assert_eq!(before_restart.seats[0].role, "implementer");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    assert_eq!(
        reopened
            .submit(RuntimeCommand::CreateProject {
                command_id: create_project,
                project,
                name: "Runtime project".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap(),
        project_receipt
    );
    assert_eq!(
        reopened
            .submit(RuntimeCommand::CreateSeat {
                command_id: create_seat,
                project,
                seat,
                name: "Runtime seat".into(),
                role: "implementer".into(),
            })
            .await
            .unwrap(),
        seat_receipt
    );
    assert_eq!(
        reopened.project_roster(project, 10).await.unwrap(),
        before_restart
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_runtime_project_list_mutations_persist_and_validate_roots() {
    let directory = TempDir::new().unwrap();
    let root_a = directory.path().join("workspace-a");
    let root_b = directory.path().join("workspace-b");
    std::fs::create_dir(&root_a).unwrap();
    std::fs::create_dir(&root_b).unwrap();
    let database = directory.path().join("hull.sqlite3");
    let first = ProjectId::new();
    let second = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: first,
            name: "First".into(),
            root: Some(root_a.clone()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: second,
            name: "Second".into(),
            root: Some(root_b.clone()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::RenameProject {
            command_id: CommandId::new(),
            project: first,
            name: "Renamed".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::ReorderProject {
            command_id: CommandId::new(),
            project: second,
            before: Some(first),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::ArchiveProject {
            command_id: CommandId::new(),
            project: first,
            archived: true,
        })
        .await
        .unwrap();
    let page = runtime.list_projects(0, 1).await.unwrap();
    assert_eq!(page.projects.len(), 1);
    assert_eq!(page.projects[0].id, second);
    assert_eq!(
        canonical_root(page.projects[0].root.as_deref()),
        canonical_root(Some(&root_b))
    );
    assert_eq!(page.next_offset, Some(1));
    let archived = runtime.list_projects(1, 1).await.unwrap();
    assert_eq!(archived.projects[0].id, first);
    assert_eq!(archived.projects[0].name, "Renamed");
    assert!(archived.projects[0].archived_at.is_some());
    assert_eq!(archived.next_offset, None);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let reopened = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let persisted = reopened.list_projects(0, 10).await.unwrap();
    assert_eq!(persisted.projects.len(), 2);
    assert_eq!(persisted.projects[0].id, second);
    assert_eq!(
        canonical_root(persisted.projects[0].root.as_deref()),
        canonical_root(Some(&root_b))
    );
    assert_eq!(persisted.projects[1].id, first);
    assert_eq!(persisted.projects[1].name, "Renamed");
    assert!(persisted.projects[1].archived_at.is_some());
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_runtime_rejects_invalid_project_roots_without_committing() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let file_root = directory.path().join("not-a-directory");
    std::fs::write(&file_root, "file").unwrap();
    let runtime = Runtime::new(
        Store::open(&database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();

    for root in [directory.path().join("missing"), file_root] {
        assert!(matches!(
            runtime
                .submit(RuntimeCommand::CreateProject {
                    command_id: CommandId::new(),
                    project: ProjectId::new(),
                    name: "Invalid root".into(),
                    root: Some(root),
                })
                .await,
            Err(hull_runtime::RuntimeError::InvalidProjectRoot)
        ));
        assert_eq!(
            runtime.list_projects(0, 10).await.unwrap().projects,
            Vec::new()
        );
    }

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
