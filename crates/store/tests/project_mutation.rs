use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash, OwnerFence, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId, SourceRevision,
    TaskId, Timestamp,
};
use hull_store::{
    ProjectMutationAfterImage, ProjectMutationSnapshotState, StagedWriteBatchMember,
    StagedWriteBatchOutcome, Store,
};
use std::io::Cursor;
use tempfile::TempDir;

fn create_project_and_run(
    store: &Store,
    owner: SeatId,
    project: ProjectId,
) -> (OwnerFence, RunContext) {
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
    let fence = store
        .acquire_owner(
            project,
            owner,
            "project-mutation-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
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
    store.begin_run(CommandId::new(), run.clone()).unwrap();
    (fence, run)
}

fn capture_mutation_rounds(
    store: &Store,
    project_root: &std::path::Path,
    project: ProjectId,
    run: RunId,
    owner: SeatId,
    fence: OwnerFence,
    rounds: std::ops::RangeInclusive<u64>,
) {
    for tool_round in rounds {
        store
            .capture_project_mutation_before(
                project_root,
                project,
                run,
                owner,
                tool_round,
                &ProjectRelativePath::new("small.txt").unwrap(),
                fence,
            )
            .unwrap();
    }
}

fn assert_no_round_snapshots(
    store: &Store,
    project: ProjectId,
    run: RunId,
    owner: SeatId,
    tool_round: u64,
    fence: OwnerFence,
) {
    assert_eq!(
        store
            .project_mutation_snapshots(project, run, owner, tool_round, fence)
            .unwrap(),
        Vec::new()
    );
}

fn complete_test_run(store: &Store, run: &RunContext, fence: OwnerFence) {
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run.run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: run.sources[0].clone(),
                credential_ref: None,
            },
            fence,
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run.run,
            attempt,
            AttemptState::Completed,
            fence,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run.run, RunState::Completed, fence)
        .unwrap();
}

fn finish_run_without_attempt(store: &Store, run: RunId, fence: OwnerFence) {
    store
        .transition_run(CommandId::new(), run, RunState::Completed, fence)
        .unwrap();
}

#[test]
fn staged_batch_install_updates_files_and_undo_images_together() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("update.txt"), b"before update").unwrap();
    std::fs::write(project_root.join("delete.txt"), b"before delete").unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run) = create_project_and_run(&store, owner, project);
    let paths = ["update.txt", "delete.txt", "add.txt"];
    let mut members = Vec::new();
    for path in paths {
        let path = ProjectRelativePath::new(path).unwrap();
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
        let after = match path.as_str() {
            "update.txt" => Some(Cursor::new(b"after update".to_vec())),
            "delete.txt" => None,
            _ => Some(Cursor::new(b"new file".to_vec())),
        };
        members.push(StagedWriteBatchMember {
            path,
            expected_hash: capture.observed_hash,
            after,
            discard_snapshot_on_rollback: capture.newly_captured,
            undo_unavailable_on_install: capture.undo_unavailable_on_install,
        });
    }
    let batch = CommandId::new();
    store
        .prepare_staged_write_batch(batch, &project_root, project, run.run, 1, members, fence)
        .unwrap();

    let result = store
        .install_staged_write_batch(&project_root, batch, fence)
        .unwrap();

    assert_eq!(result.outcome, StagedWriteBatchOutcome::Installed);
    assert_eq!(
        std::fs::read(project_root.join("update.txt")).unwrap(),
        b"after update"
    );
    assert_eq!(
        std::fs::read(project_root.join("add.txt")).unwrap(),
        b"new file"
    );
    assert!(!project_root.join("delete.txt").exists());
    let snapshots = store
        .project_mutation_snapshots(project, run.run, owner, 1, fence)
        .unwrap();
    assert_eq!(snapshots.len(), 3);
    assert!(
        snapshots
            .iter()
            .all(|snapshot| { snapshot.state == ProjectMutationSnapshotState::Installed })
    );
    assert_eq!(
        snapshots
            .iter()
            .find(|snapshot| snapshot.path.as_str() == "delete.txt")
            .unwrap()
            .after_hash,
        None
    );
}

#[test]
fn prepared_batch_recovery_rolls_back_and_discards_only_new_snapshots() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("small.txt"), b"before").unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run, batch) = {
        let store = Store::open(&database).unwrap();
        let (fence, run) = create_project_and_run(&store, owner, project);
        let path = ProjectRelativePath::new("small.txt").unwrap();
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
        let batch = CommandId::new();
        store
            .prepare_staged_write_batch(
                batch,
                &project_root,
                project,
                run.run,
                1,
                vec![StagedWriteBatchMember {
                    path,
                    expected_hash: capture.observed_hash,
                    after: Some(Cursor::new(b"after".to_vec())),
                    discard_snapshot_on_rollback: capture.newly_captured,
                    undo_unavailable_on_install: capture.undo_unavailable_on_install,
                }],
                fence,
            )
            .unwrap();
        (fence, run, batch)
    };
    let store = Store::open(&database).unwrap();

    let results = store
        .reconcile_staged_write_batches_for_project(&project_root, project, 10)
        .unwrap();

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].outcome, StagedWriteBatchOutcome::RolledBack);
    assert_eq!(
        std::fs::read(project_root.join("small.txt")).unwrap(),
        b"before"
    );
    assert_no_round_snapshots(&store, project, run.run, owner, 1, fence);
    assert_eq!(
        store
            .install_staged_write_batch(&project_root, batch, fence)
            .unwrap()
            .outcome,
        StagedWriteBatchOutcome::RolledBack
    );
}

#[test]
fn batch_recovery_preserves_third_party_changes_and_pending_snapshots() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("small.txt"), b"before").unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run) = create_project_and_run(&store, owner, project);
    let path = ProjectRelativePath::new("small.txt").unwrap();
    let capture = store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &path, fence)
        .unwrap();
    store
        .prepare_staged_write_batch(
            CommandId::new(),
            &project_root,
            project,
            run.run,
            1,
            vec![StagedWriteBatchMember {
                path,
                expected_hash: capture.observed_hash,
                after: Some(Cursor::new(b"agent after".to_vec())),
                discard_snapshot_on_rollback: capture.newly_captured,
                undo_unavailable_on_install: capture.undo_unavailable_on_install,
            }],
            fence,
        )
        .unwrap();
    std::fs::write(project_root.join("small.txt"), b"external edit").unwrap();

    let results = store
        .reconcile_staged_write_batches_for_project(&project_root, project, 10)
        .unwrap();

    assert_eq!(results[0].outcome, StagedWriteBatchOutcome::Conflict);
    assert_eq!(
        std::fs::read(project_root.join("small.txt")).unwrap(),
        b"external edit"
    );
    let snapshots = store
        .project_mutation_snapshots(project, run.run, owner, 1, fence)
        .unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].state, ProjectMutationSnapshotState::Pending);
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
    let (fence, run) = create_project_and_run(&store, owner, project);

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
fn installed_before_images_survive_store_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("notes.txt"), b"before").unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let store = Store::open(&database).unwrap();
    let (fence, run) = create_project_and_run(&store, owner, project);
    let path = ProjectRelativePath::new("notes.txt").unwrap();
    let capture = store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &path, fence)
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
    finish_run_without_attempt(&store, run.run, fence);
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let snapshots = reopened
        .project_mutation_snapshots(project, run.run, owner, 1, fence)
        .unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].before_bytes.as_deref(), Some(&b"before"[..]));
    assert_eq!(snapshots[0].after_hash, Some(ContentHash::sha256(b"after")));
    assert_eq!(snapshots[0].state, ProjectMutationSnapshotState::Installed);
}

#[test]
fn retention_prunes_oldest_tool_rounds() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("notes.txt"), b"before").unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run) = create_project_and_run(&store, owner, project);

    for tool_round in 1..=51 {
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
    finish_run_without_attempt(&store, run.run, fence);
}

#[test]
fn oversized_before_image_marks_undo_unavailable_without_blocking_capture() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("small.txt"), b"small before image").unwrap();
    let oversized = vec![b'x'; 8 * 1024 * 1024 + 1];
    std::fs::write(project_root.join("large.txt"), &oversized).unwrap();
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run) = create_project_and_run(&store, owner, project);
    let small_capture = store
        .capture_project_mutation_before(
            &project_root,
            project,
            run.run,
            owner,
            1,
            &ProjectRelativePath::new("small.txt").unwrap(),
            fence,
        )
        .unwrap();
    assert!(small_capture.snapshot_available);

    let capture = store
        .capture_project_mutation_before(
            &project_root,
            project,
            run.run,
            owner,
            1,
            &ProjectRelativePath::new("large.txt").unwrap(),
            fence,
        )
        .unwrap();

    assert_eq!(capture.observed_hash, Some(ContentHash::sha256(&oversized)));
    assert!(!capture.newly_captured);
    assert!(!capture.snapshot_available);
    assert!(capture.undo_unavailable_on_install);
    let command = CommandId::new();
    store
        .prepare_staged_write_for_mutation_round(
            command,
            &project_root,
            project,
            run.run,
            ProjectRelativePath::new("large.txt").unwrap(),
            capture.observed_hash,
            b"replacement",
            fence,
            1,
        )
        .unwrap();
    let record = store
        .install_staged_write(&project_root, command, fence)
        .unwrap();
    assert_eq!(record.status, hull_core::FileWriteStatus::Installed);
    assert_eq!(
        std::fs::read(project_root.join("large.txt")).unwrap(),
        b"replacement"
    );
    assert_no_round_snapshots(&store, project, run.run, owner, 1, fence);
    assert_eq!(
        store
            .project_mutation_rounds_for_undo(project, owner)
            .unwrap()
            .len(),
        0
    );
    capture_mutation_rounds(
        &store,
        &project_root,
        project,
        run.run,
        owner,
        fence,
        2..=52,
    );
    complete_test_run(&store, &run, fence);
    drop(store);
    let reopened = Store::open(&database).unwrap();
    assert_eq!(
        reopened
            .project_mutation_rounds_for_undo(project, owner)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        reopened
            .project_mutation_snapshots(project, run.run, owner, 1, fence)
            .unwrap(),
        Vec::new()
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "This regression verifies the complete capture, install, conflict, and preserved-undo transaction sequence."
)]
fn rejected_oversized_write_preserves_prior_installed_undo_snapshot() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("small.txt"), b"small before").unwrap();
    std::fs::write(
        project_root.join("large.txt"),
        vec![b'x'; 8 * 1024 * 1024 + 1],
    )
    .unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run) = create_project_and_run(&store, owner, project);
    let small_path = ProjectRelativePath::new("small.txt").unwrap();
    store
        .capture_project_mutation_before(
            &project_root,
            project,
            run.run,
            owner,
            1,
            &small_path,
            fence,
        )
        .unwrap();
    let small_write = store
        .prepare_staged_write(
            CommandId::new(),
            &project_root,
            project,
            run.run,
            small_path.clone(),
            Some(ContentHash::sha256(b"small before")),
            b"small after",
            fence,
        )
        .unwrap();
    let small_record = store
        .install_staged_write(&project_root, small_write.command_id, fence)
        .unwrap();
    store
        .complete_project_mutation_snapshot(
            project,
            run.run,
            owner,
            1,
            &small_path,
            &small_record.new_hash,
            fence,
        )
        .unwrap();

    let large_path = ProjectRelativePath::new("large.txt").unwrap();
    let large_capture = store
        .capture_project_mutation_before(
            &project_root,
            project,
            run.run,
            owner,
            1,
            &large_path,
            fence,
        )
        .unwrap();
    assert!(large_capture.undo_unavailable_on_install);
    assert_eq!(
        store
            .project_mutation_snapshots(project, run.run, owner, 1, fence)
            .unwrap()
            .len(),
        1
    );
    let large_write = store
        .prepare_staged_write_for_mutation_round(
            CommandId::new(),
            &project_root,
            project,
            run.run,
            large_path.clone(),
            large_capture.observed_hash,
            b"replacement",
            fence,
            1,
        )
        .unwrap();
    std::fs::write(project_root.join("large.txt"), b"human edit").unwrap();
    let rejected = store
        .install_staged_write(&project_root, large_write.command_id, fence)
        .unwrap();
    assert_eq!(rejected.status, hull_core::FileWriteStatus::Conflict);
    let snapshots = store
        .project_mutation_snapshots(project, run.run, owner, 1, fence)
        .unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].path, small_path);
    assert_eq!(snapshots[0].state, ProjectMutationSnapshotState::Installed);
    finish_run_without_attempt(&store, run.run, fence);
}

#[test]
fn rejected_oversized_write_allows_empty_round_cleanup() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let oversized = vec![b'x'; 8 * 1024 * 1024 + 1];
    std::fs::write(project_root.join("large.txt"), &oversized).unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run) = create_project_and_run(&store, owner, project);
    let path = ProjectRelativePath::new("large.txt").unwrap();
    let capture = store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &path, fence)
        .unwrap();
    assert!(capture.undo_unavailable_on_install);
    let write = store
        .prepare_staged_write_for_mutation_round(
            CommandId::new(),
            &project_root,
            project,
            run.run,
            path.clone(),
            capture.observed_hash,
            b"replacement",
            fence,
            1,
        )
        .unwrap();
    std::fs::write(project_root.join("large.txt"), b"concurrent human edit").unwrap();
    let rejected = store
        .install_staged_write(&project_root, write.command_id, fence)
        .unwrap();
    assert_eq!(rejected.status, hull_core::FileWriteStatus::Conflict);

    store
        .discard_project_mutation_capture(project, run.run, owner, 1, &path, fence)
        .unwrap();
    assert_eq!(
        store
            .project_mutation_rounds_for_undo(project, owner)
            .unwrap(),
        Vec::new()
    );
    finish_run_without_attempt(&store, run.run, fence);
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
    let (fence, run) = create_project_and_run(&store, owner, project);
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
    let (fence, run) = create_project_and_run(&store, owner, project);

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
        .transition_run(CommandId::new(), run.run, RunState::Completed, fence)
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
