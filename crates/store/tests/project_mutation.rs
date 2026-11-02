use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash, OwnerFence, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId, SourceRevision,
    TaskId, Timestamp,
};
use hull_store::{
    CURRENT_SCHEMA_VERSION, PatchRecoveryChange, ProjectMutationAfterImage,
    ProjectMutationSnapshotState, RecoveryStart, Store, StoreError,
};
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

fn capture_rounds_and_assert_history_evicted(
    store: &Store,
    project_root: &std::path::Path,
    project: ProjectId,
    run: RunId,
    owner: SeatId,
    fence: OwnerFence,
    rounds: std::ops::RangeInclusive<u64>,
) {
    capture_mutation_rounds(store, project_root, project, run, owner, fence, rounds);
    assert!(
        store
            .project_mutation_history_evicted(owner, fence)
            .unwrap()
    );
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

fn complete_test_run(
    store: &Store,
    run: &RunContext,
    fence: OwnerFence,
    operation: hull_store::ProjectOperationPermit,
) {
    let attempt = AttemptId::new();
    operation.bind_generation(run.run, attempt).unwrap();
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
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run.run,
            attempt,
            AttemptState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run.run,
            RunState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    operation.complete_generation(store).unwrap();
}

#[cfg(unix)]
fn assert_prepared_journal_uses_immediate_mode(
    initial: Option<(&[u8], u32)>,
    expected_undo_mode: Option<u32>,
) {
    use std::os::unix::fs::PermissionsExt;

    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run, operation) = create_project_and_run(&store, owner, project);
    let worker = operation.as_ref().fork_worker().unwrap();
    let path = ProjectRelativePath::new("script.sh").unwrap();
    let target = project_root.join(path.as_str());

    if let Some((bytes, mode)) = initial {
        std::fs::write(&target, bytes).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    let first_capture = store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &path, fence)
        .unwrap();
    assert_eq!(first_capture.observed_mode, initial.map(|(_, mode)| mode));
    let intermediate = b"present before patch\n";
    std::fs::write(&target, intermediate).unwrap();
    let intermediate_mode = initial.map_or(0o644, |(_, mode)| mode);
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(intermediate_mode)).unwrap();
    store
        .complete_project_mutation_snapshot(
            project,
            run.run,
            owner,
            1,
            &path,
            &ContentHash::sha256(intermediate),
            fence,
        )
        .unwrap();

    // A later chmod in this round must not replace the original Undo mode.
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o751)).unwrap();
    let patch_capture = store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &path, fence)
        .unwrap();
    assert_eq!(patch_capture.observed_mode, Some(0o751));
    assert!(!patch_capture.newly_captured);
    store
        .prepare_patch_recovery_batch(
            &project_root,
            project,
            run.run,
            owner,
            1,
            fence,
            &[PatchRecoveryChange {
                path: path.clone(),
                before: Some(intermediate.to_vec()),
                before_mode: patch_capture.observed_mode,
                after: None,
                after_mode: None,
                newly_captured_snapshot: false,
            }],
            &worker.as_ref(),
        )
        .unwrap();

    let undo_round = store
        .project_mutation_rounds_for_undo(project, owner)
        .unwrap()
        .into_iter()
        .find(|round| round.run == run.run && round.tool_round == 1)
        .unwrap();
    let undo_snapshot = store
        .project_mutation_snapshots_for_undo(&undo_round)
        .unwrap()
        .into_iter()
        .find(|snapshot| snapshot.path == path)
        .unwrap();
    assert_eq!(undo_snapshot.before_mode, expected_undo_mode);

    // The prepared patch deletes the current file. Reopen Store to exercise durable recovery data.
    std::fs::remove_file(&target).unwrap();
    worker.complete_after_quiescence().unwrap();
    drop(operation);
    drop(store);
    let store = Store::open(&database).unwrap();
    let RecoveryStart::Lease(recovery) = store.begin_project_recovery(project).unwrap() else {
        panic!("prepared patch must be loaded under recovery ownership");
    };
    let batches = store
        .load_patch_recovery_batches(project, &recovery.as_ref())
        .unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].members.len(), 1);
    assert_eq!(batches[0].members[0].before_mode, Some(0o751));
}

#[cfg(unix)]
#[test]
fn patch_recovery_keeps_immediate_mode_after_create_then_delete_in_one_round() {
    assert_prepared_journal_uses_immediate_mode(None, None);
}

#[cfg(unix)]
#[test]
fn patch_recovery_uses_mode_changed_later_in_the_same_round() {
    assert_prepared_journal_uses_immediate_mode(Some((b"original bytes\n", 0o644)), Some(0o644));
}

fn finish_run_without_attempt(
    store: &Store,
    run: RunId,
    fence: OwnerFence,
    operation: hull_store::ProjectOperationPermit,
) {
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    operation
        .complete_rejected_run_admission(store, run, AttemptId::new())
        .unwrap();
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
#[allow(
    clippy::too_many_lines,
    reason = "Keeps the complete commit, repeated-patch, and rollback-settlement journal sequence together."
)]
fn prepared_patch_journal_commits_complete_undo_and_settles_rollback_only() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("remove.txt"), b"remove before").unwrap();
    std::fs::write(project_root.join("keep.txt"), b"keep before").unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run, operation) = create_project_and_run(&store, owner, project);
    let worker = operation.as_ref().fork_worker().unwrap();
    let worker_ref = worker.as_ref();
    let remove_path = ProjectRelativePath::new("remove.txt").unwrap();
    let add_path = ProjectRelativePath::new("added.txt").unwrap();
    let remove_capture = store
        .capture_project_mutation_before(
            &project_root,
            project,
            run.run,
            owner,
            1,
            &remove_path,
            fence,
        )
        .unwrap();
    let add_capture = store
        .capture_project_mutation_before(
            &project_root,
            project,
            run.run,
            owner,
            1,
            &add_path,
            fence,
        )
        .unwrap();
    assert!(remove_capture.newly_captured && add_capture.newly_captured);
    let changes = vec![
        PatchRecoveryChange {
            path: remove_path.clone(),
            before: Some(b"remove before".to_vec()),
            before_mode: remove_capture.observed_mode,
            after: None,
            after_mode: None,
            newly_captured_snapshot: true,
        },
        PatchRecoveryChange {
            path: add_path.clone(),
            before: None,
            before_mode: add_capture.observed_mode,
            after: Some(b"added after".to_vec()),
            after_mode: Some(0o644),
            newly_captured_snapshot: true,
        },
    ];
    store
        .prepare_patch_recovery_batch(
            &project_root,
            project,
            run.run,
            owner,
            1,
            fence,
            &changes,
            &worker_ref,
        )
        .unwrap();

    std::fs::remove_file(project_root.join("remove.txt")).unwrap();
    std::fs::write(project_root.join("added.txt"), b"added after").unwrap();
    store
        .commit_patch_recovery_batch(project, run.run, owner, 1, fence, &changes, &worker_ref)
        .unwrap();

    let repeated_capture = store
        .capture_project_mutation_before(
            &project_root,
            project,
            run.run,
            owner,
            1,
            &remove_path,
            fence,
        )
        .unwrap();
    assert!(!repeated_capture.newly_captured);
    assert_eq!(repeated_capture.observed_hash, None);
    let repeated_patch = [PatchRecoveryChange {
        path: remove_path.clone(),
        before: None,
        before_mode: repeated_capture.observed_mode,
        after: Some(b"remove recreated".to_vec()),
        after_mode: None,
        newly_captured_snapshot: false,
    }];
    store
        .prepare_patch_recovery_batch(
            &project_root,
            project,
            run.run,
            owner,
            1,
            fence,
            &repeated_patch,
            &worker_ref,
        )
        .unwrap();
    store
        .settle_rolled_back_patch_batch(project, run.run, owner, 1, fence, &worker_ref)
        .unwrap();

    let snapshots = store
        .project_mutation_snapshots(project, run.run, owner, 1, fence)
        .unwrap();
    assert_eq!(snapshots.len(), 2);
    let removed = snapshots
        .iter()
        .find(|snapshot| snapshot.path == remove_path)
        .unwrap();
    assert_eq!(removed.before_bytes.as_deref(), Some(&b"remove before"[..]));
    assert_eq!(removed.after_hash, None);
    assert_eq!(removed.state, ProjectMutationSnapshotState::Installed);
    let added = snapshots
        .iter()
        .find(|snapshot| snapshot.path == add_path)
        .unwrap();
    assert_eq!(added.before_bytes, None);
    assert_eq!(added.after_hash, Some(ContentHash::sha256(b"added after")));
    assert_eq!(added.state, ProjectMutationSnapshotState::Installed);

    let keep_path = ProjectRelativePath::new("keep.txt").unwrap();
    let keep_capture = store
        .capture_project_mutation_before(
            &project_root,
            project,
            run.run,
            owner,
            2,
            &keep_path,
            fence,
        )
        .unwrap();
    store
        .prepare_patch_recovery_batch(
            &project_root,
            project,
            run.run,
            owner,
            2,
            fence,
            &[PatchRecoveryChange {
                path: keep_path.clone(),
                before: Some(b"keep before".to_vec()),
                before_mode: keep_capture.observed_mode,
                after: Some(b"keep after".to_vec()),
                after_mode: None,
                newly_captured_snapshot: true,
            }],
            &worker_ref,
        )
        .unwrap();
    store
        .settle_rolled_back_patch_batch(project, run.run, owner, 2, fence, &worker_ref)
        .unwrap();
    assert_eq!(
        store
            .project_mutation_snapshots(project, run.run, owner, 1, fence)
            .unwrap()
            .len(),
        2,
        "settling a rolled-back patch must preserve completed Undo history"
    );
    assert_no_round_snapshots(&store, project, run.run, owner, 2, fence);

    drop(worker);
    complete_test_run(&store, &run, fence, operation);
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
    let (fence, run, operation) = create_project_and_run(&store, owner, project);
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
    assert!(
        !store
            .project_mutation_history_evicted(owner, fence)
            .unwrap()
    );
    finish_run_without_attempt(&store, run.run, fence, operation);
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
fn pending_patch_snapshot_prevents_recovery_completion() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("pending.txt"), b"before image").unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run, operation) = create_project_and_run(&store, owner, project);

    store
        .capture_project_mutation_before(
            &project_root,
            project,
            run.run,
            owner,
            1,
            &ProjectRelativePath::new("pending.txt").unwrap(),
            fence,
        )
        .unwrap();
    complete_test_run(&store, &run, fence, operation);
    assert!(
        store
            .startup_recovery_snapshot(project, 10, 10)
            .unwrap()
            .pending_project_mutation_snapshots
    );
    drop(store);

    let reopened = Store::open(database).unwrap();
    let RecoveryStart::Lease(lease) = reopened.begin_project_recovery(project).unwrap() else {
        panic!("new Store must require project recovery");
    };

    assert!(matches!(
        lease.finish(&reopened),
        Err(StoreError::RecoveryBlocked)
    ));
}

#[test]
fn retention_marks_evictions_across_tool_rounds() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("notes.txt"), b"before").unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let (fence, run, operation) = create_project_and_run(&store, owner, project);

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
    assert!(
        store
            .project_mutation_history_evicted(owner, fence)
            .unwrap()
    );
    finish_run_without_attempt(&store, run.run, fence, operation);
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
    let (fence, run, operation) = create_project_and_run(&store, owner, project);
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
            &operation.as_ref(),
            1,
        )
        .unwrap();
    let record = store
        .install_staged_write(&project_root, command, fence, &operation.as_ref())
        .unwrap();
    assert_eq!(record.status, hull_core::FileWriteStatus::Installed);
    assert_eq!(
        std::fs::read(project_root.join("large.txt")).unwrap(),
        b"replacement"
    );
    assert_no_round_snapshots(&store, project, run.run, owner, 1, fence);
    assert!(
        !store
            .project_mutation_history_evicted(owner, fence)
            .unwrap()
    );
    assert_eq!(
        store
            .project_mutation_rounds_for_undo(project, owner)
            .unwrap()
            .len(),
        0
    );
    capture_rounds_and_assert_history_evicted(
        &store,
        &project_root,
        project,
        run.run,
        owner,
        fence,
        2..=52,
    );
    complete_test_run(&store, &run, fence, operation);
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
    let (fence, run, operation) = create_project_and_run(&store, owner, project);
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
            &operation.as_ref(),
        )
        .unwrap();
    let small_record = store
        .install_staged_write(
            &project_root,
            small_write.command_id,
            fence,
            &operation.as_ref(),
        )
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
            &operation.as_ref(),
            1,
        )
        .unwrap();
    std::fs::write(project_root.join("large.txt"), b"human edit").unwrap();
    let rejected = store
        .install_staged_write(
            &project_root,
            large_write.command_id,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert_eq!(rejected.status, hull_core::FileWriteStatus::Conflict);
    let snapshots = store
        .project_mutation_snapshots(project, run.run, owner, 1, fence)
        .unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].path, small_path);
    assert_eq!(snapshots[0].state, ProjectMutationSnapshotState::Installed);
    finish_run_without_attempt(&store, run.run, fence, operation);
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
    let (fence, run, operation) = create_project_and_run(&store, owner, project);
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
            &operation.as_ref(),
            1,
        )
        .unwrap();
    std::fs::write(project_root.join("large.txt"), b"concurrent human edit").unwrap();
    let rejected = store
        .install_staged_write(&project_root, write.command_id, fence, &operation.as_ref())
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
    finish_run_without_attempt(&store, run.run, fence, operation);
}

#[test]
fn schema_36_migrates_staged_writes_with_undo_marker() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    drop(Store::open(&database).unwrap());

    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "DROP INDEX IF EXISTS one_prepared_patch_mutation_round_per_project; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_new_snapshot; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_mode; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_hash; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_exists; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_before_mode; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_before_bytes; ALTER TABLE project_mutation_snapshots DROP COLUMN before_mode; ALTER TABLE project_mutation_rounds DROP COLUMN patch_member_count; ALTER TABLE project_mutation_rounds DROP COLUMN patch_state;
             ALTER TABLE staged_writes DROP COLUMN undo_unavailable_round_id;
             DROP TABLE work_outcomes;
             ALTER TABLE work_acceptances DROP COLUMN outcome_revision;
             DROP TABLE host_conversation_draft;
             DROP TABLE host_conversation_turns;
             DROP INDEX manual_compact_caller_requests_by_seat;
             DROP TABLE manual_compact_caller_requests;
             DROP TABLE routine_send_command_reservations;
             DROP TABLE routine_send_operations;
             DROP TABLE user_behavior_cursors;
             DROP TRIGGER IF EXISTS blocked_run_resumes_reject_generic_attempts;
             DROP TABLE IF EXISTS blocked_run_resumes;
             ALTER TABLE seats DROP COLUMN working_directory_path;
             ALTER TABLE seats DROP COLUMN working_directory_revision;
             ALTER TABLE attempts DROP COLUMN provider_dispatch_certainty;
             ALTER TABLE wake_intents DROP COLUMN continuation_context;
             PRAGMA user_version=36;",
        )
        .unwrap();
    drop(connection);

    drop(Store::open(&database).unwrap());
    let migrated = rusqlite::Connection::open(&database).unwrap();
    let version: i64 = migrated
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    let has_marker: bool = migrated
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('staged_writes')
                            WHERE name='undo_unavailable_round_id')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    assert!(has_marker);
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
