use super::*;
#[test]
fn task_input_creation_is_atomic_and_replay_binds_the_exact_artifact() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    super::super::ensure_test_seat(&store, project, owner).unwrap();
    let task = TaskId::new();
    let queue_item = QueueItemId::new();
    let command = CommandId::new();
    let input = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .unwrap(),
        content_hash: ContentHash::sha256(b"exact authored prompt bytes"),
        media_type: Some("application/json".into()),
    };

    let receipt = store
        .create_task_with_input(CreateTaskWithInput {
            command_id: command,
            project,
            task,
            title: "First line".into(),
            queue_item: Some(queue_item),
            owner,
            input: input.clone(),
        })
        .unwrap();
    assert_eq!(
        store.task_execution_input(project, task).unwrap(),
        Some(input.clone())
    );
    assert_eq!(
        store
            .create_task_with_input(CreateTaskWithInput {
                command_id: command,
                project,
                task,
                title: "First line".into(),
                queue_item: Some(queue_item),
                owner,
                input: input.clone(),
            },)
            .unwrap(),
        receipt,
        "an exact command replay returns the original task and queue receipt"
    );

    let mut changed_input = input;
    changed_input.content_hash = ContentHash::sha256(b"changed prompt bytes");
    assert!(matches!(
        store.create_task_with_input(CreateTaskWithInput {
            command_id: command,
            project,
            task,
            title: "First line".into(),
            queue_item: Some(queue_item),
            owner,
            input: changed_input,
        },),
        Err(StoreError::CommandPayloadConflict)
    ));

    drop(store);
    let reopened = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    assert_eq!(
        reopened.task_execution_input(project, task).unwrap(),
        Some(ArtifactRef {
            path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
                .unwrap(),
            content_hash: ContentHash::sha256(b"exact authored prompt bytes"),
            media_type: Some("application/json".into()),
        })
    );
}

#[test]
fn failed_task_input_creation_leaves_no_partial_task() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    super::super::ensure_test_seat(&store, project, owner).unwrap();
    let occupied_queue_item = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            TaskId::new(),
            "Existing task",
            occupied_queue_item,
            owner,
        )
        .unwrap();
    let task = TaskId::new();
    let input = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .unwrap(),
        content_hash: ContentHash::sha256(b"exact authored prompt bytes"),
        media_type: Some("application/json".into()),
    };

    assert!(
        store
            .create_task_with_input(CreateTaskWithInput {
                command_id: CommandId::new(),
                project,
                task,
                title: "Should roll back".into(),
                queue_item: Some(occupied_queue_item),
                owner,
                input,
            },)
            .is_err()
    );
    assert!(matches!(
        store.task_execution_input(project, task),
        Err(StoreError::TaskNotFound)
    ));
}
