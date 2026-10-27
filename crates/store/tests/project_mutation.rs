use hull_core::{
    CommandId, ContentHash, OwnerFence, ProjectId, ProjectRelativePath, QueueItemId, RunContext,
    RunId, RunState, Scope, SeatId, SourceRevision, TaskId, Timestamp,
};
use hull_store::{ProjectMutationAfterImage, ProjectMutationSnapshotState, Store, StoreError};
use tempfile::TempDir;

fn create_project_and_run(
    store: &Store,
    owner: SeatId,
    project: ProjectId,
) -> (OwnerFence, RunContext, hull_store::ProjectOperationPermit) {
    store
        .create_project(CommandId::new(), project, "Mutation snapshots")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "Builder", "builder")
        .unwrap();
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Capture edits",
            QueueItemId::new(),
            owner,
        )
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            owner,
            "project-mutation-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let run = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        fence,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"instructions"),
        )],
    );
    store
        .begin_run(CommandId::new(), run.clone(), &operation.as_ref())
        .unwrap();
    (fence, run, operation)
}

#[test]
fn multiple_file_before_images_are_retained_for_the_same_tool_round() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("one.txt"), b"one before").unwrap();
    std::fs::write(project_root.join("two.txt"), b"two before").unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run, _operation) = create_project_and_run(&store, owner, project);

    for (path, before, after) in [
        ("one.txt", b"one before".as_slice(), b"one after".as_slice()),
        ("two.txt", b"two before".as_slice(), b"two after".as_slice()),
    ] {
        let relative = ProjectRelativePath::new(path).unwrap();
        let capture = store
            .capture_project_mutation_before(
                &project_root,
                project,
                run.run,
                owner,
                1,
                &relative,
                fence,
            )
            .unwrap();
        assert_eq!(capture.observed_hash, Some(ContentHash::sha256(before)));
        store
            .complete_project_mutation_snapshot(
                project,
                run.run,
                owner,
                1,
                &relative,
                &ContentHash::sha256(after),
                fence,
            )
            .unwrap();
    }

    let snapshots = store
        .project_mutation_snapshots(project, run.run, owner, 1, fence)
        .unwrap();
    assert_eq!(snapshots.len(), 2);
    assert_eq!(snapshots[0].path.as_str(), "one.txt");
    assert_eq!(
        snapshots[0].before_bytes.as_deref(),
        Some(&b"one before"[..])
    );
    assert_eq!(snapshots[1].path.as_str(), "two.txt");
    assert_eq!(
        snapshots[1].before_bytes.as_deref(),
        Some(&b"two before"[..])
    );
}

#[test]
fn installed_before_images_survive_store_reopen_and_retention_marks_evictions() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("notes.txt"), b"before").unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let run;
    let operation;
    let fence;
    {
        let store = Store::open(&database).unwrap();
        (fence, run, operation) = create_project_and_run(&store, owner, project);
        let path = ProjectRelativePath::new("notes.txt").unwrap();
        let capture = store
            .capture_project_mutation_before(
                &project_root,
                project,
                run.run,
                owner,
                1,
                &path,
                fence,
            )
            .unwrap();
        assert!(capture.snapshot_available);
        assert!(capture.newly_captured);
        assert_eq!(capture.observed_hash, Some(ContentHash::sha256(b"before")));
        store
            .complete_project_mutation_snapshot(
                project,
                run.run,
                owner,
                1,
                &path,
                &ContentHash::sha256(b"after"),
                fence,
            )
            .unwrap();
        let evicted = store
            .project_mutation_history_evicted(owner, fence)
            .unwrap();
        assert!(!evicted);
    }
    {
        drop(operation);
        let store = Store::open(&database).unwrap();
        let operation = store.begin_project_operation(project).unwrap();
        let snapshots = store
            .project_mutation_snapshots(project, run.run, owner, 1, fence)
            .unwrap();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].before_bytes.as_deref(), Some(&b"before"[..]));
        assert_eq!(snapshots[0].after_hash, Some(ContentHash::sha256(b"after")));
        assert_eq!(snapshots[0].state, ProjectMutationSnapshotState::Installed);

        for tool_round in 2..=51 {
            store
                .capture_project_mutation_before(
                    &project_root,
                    project,
                    run.run,
                    owner,
                    tool_round,
                    &ProjectRelativePath::new("notes.txt").unwrap(),
                    fence,
                )
                .unwrap();
        }
        assert_eq!(
            store
                .project_mutation_snapshots(project, run.run, owner, 1, fence)
                .unwrap(),
            Vec::new()
        );
        let retained = store
            .project_mutation_snapshots(project, run.run, owner, 2, fence)
            .unwrap();
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].state, ProjectMutationSnapshotState::Pending);
        assert!(
            store
                .project_mutation_history_evicted(owner, fence)
                .unwrap()
        );
        store
            .transition_run(
                CommandId::new(),
                run.run,
                RunState::Completed,
                fence,
                &operation.as_ref(),
            )
            .unwrap();
        let retained_after_completion = store
            .project_mutation_snapshots(project, run.run, owner, 2, fence)
            .unwrap();
        assert_eq!(retained_after_completion.len(), 1);
        assert_eq!(
            retained_after_completion[0].state,
            ProjectMutationSnapshotState::Pending
        );
    }
}

#[test]
fn oversized_before_image_is_refused_before_snapshot_or_mutation() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let oversized = vec![b'x'; 8 * 1024 * 1024 + 1];
    std::fs::write(project_root.join("large.txt"), &oversized).unwrap();
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run, _operation) = create_project_and_run(&store, owner, project);

    let result = store.capture_project_mutation_before(
        &project_root,
        project,
        run.run,
        owner,
        1,
        &ProjectRelativePath::new("large.txt").unwrap(),
        fence,
    );

    assert!(matches!(
        result,
        Err(StoreError::ProjectMutationFileTooLarge)
    ));
    assert_eq!(
        std::fs::read(project_root.join("large.txt")).unwrap(),
        oversized
    );
    assert_eq!(
        store
            .project_mutation_snapshots(project, run.run, owner, 1, fence)
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn completed_delete_snapshot_records_a_missing_after_image() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("remove.txt"), b"before\n").unwrap();
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run, _operation) = create_project_and_run(&store, owner, project);
    let path = ProjectRelativePath::new("remove.txt").unwrap();
    store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &path, fence)
        .unwrap();
    std::fs::remove_file(project_root.join("remove.txt")).unwrap();

    store
        .complete_project_mutation_snapshots(
            project,
            run.run,
            owner,
            1,
            &[ProjectMutationAfterImage {
                path,
                after_hash: None,
            }],
            fence,
        )
        .unwrap();

    let snapshots = store
        .project_mutation_snapshots(project, run.run, owner, 1, fence)
        .unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].state, ProjectMutationSnapshotState::Installed);
    assert_eq!(snapshots[0].after_hash, None);
}

#[test]
fn undo_history_lists_newest_installed_rounds_and_reads_completed_runs() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("notes.txt"), b"before").unwrap();
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run, operation) = create_project_and_run(&store, owner, project);

    for (tool_round, after) in [(1, b"first".as_slice()), (2, b"second".as_slice())] {
        let path = ProjectRelativePath::new("notes.txt").unwrap();
        store
            .capture_project_mutation_before(
                &project_root,
                project,
                run.run,
                owner,
                tool_round,
                &path,
                fence,
            )
            .unwrap();
        store
            .complete_project_mutation_snapshot(
                project,
                run.run,
                owner,
                tool_round,
                &path,
                &ContentHash::sha256(after),
                fence,
            )
            .unwrap();
        std::fs::write(project_root.join("notes.txt"), after).unwrap();
    }
    store
        .transition_run(
            CommandId::new(),
            run.run,
            RunState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();

    let rounds = store
        .project_mutation_rounds_for_undo(project, owner)
        .unwrap();
    assert_eq!(
        rounds
            .iter()
            .map(|round| round.tool_round)
            .collect::<Vec<_>>(),
        [2, 1]
    );
    assert_eq!(
        store
            .project_mutation_snapshot_count_for_undo(&rounds[0])
            .unwrap(),
        1
    );
    let snapshots = store
        .project_mutation_snapshots_for_undo(&rounds[0])
        .unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].before_bytes.as_deref(), Some(&b"first"[..]));
    assert_eq!(
        snapshots[0].after_hash,
        Some(ContentHash::sha256(b"second"))
    );
}
