use hull_core::{
    CommandId, ContentHash, ProjectId, ProjectRelativePath, RunContext, RunId, RunState, RunTarget,
    SeatId, TaskId,
};
use hull_store::{
    ProjectFileWriteError, ProjectMutationAfterImage, ProjectMutationEntryIdentity,
    ProjectMutationSnapshotState, ProjectMutationTarget, Store, StoreError,
    atomic_replace_project_file,
};
use std::{
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};
use tempfile::TempDir;

trait CompleteOneSnapshot {
    fn complete_project_mutation_snapshot(
        &self,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        path: &ProjectRelativePath,
        after_hash: &ContentHash,
    ) -> Result<(), hull_store::StoreError>;
}

impl CompleteOneSnapshot for Store {
    fn complete_project_mutation_snapshot(
        &self,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        path: &ProjectRelativePath,
        after_hash: &ContentHash,
    ) -> Result<(), hull_store::StoreError> {
        self.complete_project_mutation_snapshots(
            project,
            run,
            seat,
            tool_round,
            &[ProjectMutationAfterImage {
                snapshot_key: path.as_str().to_owned(),
                after_hash: Some(after_hash.clone()),
            }],
        )
    }
}

fn mutation_target(path: &Path, display_path: &str) -> ProjectMutationTarget {
    let absolute_path = std::fs::canonicalize(path).unwrap();
    let parent = absolute_path.parent().unwrap();
    let leaf = absolute_path.file_name().unwrap();
    let metadata = std::fs::metadata(parent).unwrap();
    let mut leaf_name_hex = String::new();
    for byte in leaf.as_bytes() {
        use std::fmt::Write as _;
        write!(&mut leaf_name_hex, "{byte:02x}").unwrap();
    }
    ProjectMutationTarget {
        absolute_path,
        display_path: display_path.to_owned(),
        identity: ProjectMutationEntryIdentity {
            parent_device: metadata.dev(),
            parent_inode: metadata.ino(),
            leaf_name_hex,
        },
    }
}

fn create_project_and_run(store: &Store, owner: SeatId, project: ProjectId) -> RunContext {
    store
        .create_project(
            CommandId::new(),
            project,
            "Mutation snapshots",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "Builder", "builder")
        .unwrap();
    let task = TaskId::new();
    store
        .create_task(CommandId::new(), project, task, "Capture edits", owner)
        .unwrap();
    let target = RunTarget::Project { project, task };
    let run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target,
            seat: owner,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    RunContext { run, owner, target }
}

fn assert_no_round_snapshots(
    store: &Store,
    project: ProjectId,
    run: RunId,
    owner: SeatId,
    tool_round: u64,
) {
    assert_eq!(
        store
            .project_mutation_snapshots(project, run, owner, tool_round)
            .unwrap(),
        Vec::new()
    );
}

fn complete_test_run(store: &Store, run: &RunContext, owner: SeatId) {
    store
        .finish_run(run.run, RunState::Completed, owner, None)
        .unwrap();
}

fn finish_run_without_attempt(store: &Store, run: RunId, owner: SeatId) {
    store
        .finish_run(run, RunState::Completed, owner, None)
        .unwrap();
}

#[cfg(unix)]
#[test]
fn new_project_files_use_normal_permissions_and_replacements_preserve_mode() {
    use std::os::unix::fs::PermissionsExt;

    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();

    let ordinary_file = project_root.join("ordinary.txt");
    std::fs::write(&ordinary_file, b"ordinary").unwrap();
    let ordinary_mode = std::fs::metadata(&ordinary_file)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    let new_path = ProjectRelativePath::new("new.txt").unwrap();
    atomic_replace_project_file(&project_root, &new_path, None, Some(&b"new"[..])).unwrap();
    assert_eq!(
        std::fs::metadata(project_root.join("new.txt"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        ordinary_mode
    );

    let existing = project_root.join("existing.txt");
    std::fs::write(&existing, b"before").unwrap();
    std::fs::set_permissions(&existing, std::fs::Permissions::from_mode(0o640)).unwrap();
    atomic_replace_project_file(
        &project_root,
        &ProjectRelativePath::new("existing.txt").unwrap(),
        Some(&ContentHash::sha256(b"before")),
        Some(&b"after"[..]),
    )
    .unwrap();
    assert_eq!(
        std::fs::metadata(existing).unwrap().permissions().mode() & 0o777,
        0o640
    );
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
    let run = create_project_and_run(&store, owner, project);

    for (path, before, after) in [
        ("one.txt", b"one before".as_slice(), b"one after".as_slice()),
        ("two.txt", b"two before".as_slice(), b"two after".as_slice()),
    ] {
        let relative = ProjectRelativePath::new(path).unwrap();
        let capture = store
            .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &relative)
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
            )
            .unwrap();
    }

    let snapshots = store
        .project_mutation_snapshots(project, run.run, owner, 1)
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
    let run = create_project_and_run(&store, owner, project);
    let path = ProjectRelativePath::new("notes.txt").unwrap();
    let capture = store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &path)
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
        )
        .unwrap();
    finish_run_without_attempt(&store, run.run, owner);
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let snapshots = reopened
        .project_mutation_snapshots(project, run.run, owner, 1)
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
    let run = create_project_and_run(&store, owner, project);

    for tool_round in 1..=51 {
        store
            .capture_project_mutation_before(
                &project_root,
                project,
                run.run,
                owner,
                tool_round,
                &ProjectRelativePath::new("notes.txt").unwrap(),
            )
            .unwrap();
    }
    assert_eq!(
        store
            .project_mutation_snapshots(project, run.run, owner, 1)
            .unwrap(),
        Vec::new()
    );
    let retained = store
        .project_mutation_snapshots(project, run.run, owner, 2)
        .unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].state, ProjectMutationSnapshotState::Pending);
    finish_run_without_attempt(&store, run.run, owner);
}

#[test]
fn large_before_image_is_restorable_within_the_seat_retention_budget() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let before_bytes = vec![b'x'; 64 * 1024 * 1024];
    let before_hash = ContentHash::sha256(&before_bytes);
    std::fs::write(project_root.join("large.txt"), &before_bytes).unwrap();
    drop(before_bytes);
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let run = create_project_and_run(&store, owner, project);
    let capture = store
        .capture_project_mutation_before(
            &project_root,
            project,
            run.run,
            owner,
            1,
            &ProjectRelativePath::new("large.txt").unwrap(),
        )
        .unwrap();
    assert_eq!(capture.observed_hash, Some(before_hash.clone()));
    assert!(capture.newly_captured);
    assert!(capture.snapshot_available);
    assert!(!capture.undo_unavailable_on_install);

    let path = ProjectRelativePath::new("large.txt").unwrap();
    let after_bytes = b"replacement";
    let after_hash = atomic_replace_project_file(
        &project_root,
        &path,
        capture.observed_hash.as_ref(),
        Some(&after_bytes[..]),
    )
    .unwrap()
    .unwrap();
    store
        .complete_project_mutation_snapshot(project, run.run, owner, 1, &path, &after_hash)
        .unwrap();
    complete_test_run(&store, &run, owner);
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let rounds = reopened
        .project_mutation_rounds_for_undo(project, owner)
        .unwrap();
    assert_eq!(rounds.len(), 1);
    let snapshots = reopened
        .project_mutation_snapshots_for_undo(&rounds[0])
        .unwrap();
    assert_eq!(snapshots.len(), 1);
    let stored_before = snapshots[0].before_bytes.as_deref().unwrap();
    assert_eq!(ContentHash::sha256(stored_before), before_hash);
    assert_eq!(
        atomic_replace_project_file(&project_root, &path, Some(&after_hash), Some(stored_before),)
            .unwrap(),
        Some(before_hash.clone())
    );
    assert_eq!(
        ContentHash::sha256(&std::fs::read(project_root.join("large.txt")).unwrap()),
        before_hash
    );
}

#[test]
fn over_budget_before_image_does_not_block_staged_sibling_write() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("sibling.txt"), b"sibling before").unwrap();
    std::fs::File::create(project_root.join("large.txt"))
        .unwrap()
        .set_len(300_u64 * 1024 * 1024)
        .unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let run = create_project_and_run(&store, owner, project);

    let sibling_path = ProjectRelativePath::new("sibling.txt").unwrap();
    let sibling_capture = store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &sibling_path)
        .unwrap();
    let sibling_after_hash = atomic_replace_project_file(
        &project_root,
        &sibling_path,
        sibling_capture.observed_hash.as_ref(),
        Some(&b"sibling after"[..]),
    )
    .unwrap()
    .unwrap();
    store
        .complete_project_mutation_snapshot(
            project,
            run.run,
            owner,
            1,
            &sibling_path,
            &sibling_after_hash,
        )
        .unwrap();

    let large_path = ProjectRelativePath::new("large.txt").unwrap();
    let large_capture = store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &large_path)
        .unwrap();
    assert!(!large_capture.snapshot_available);
    assert!(large_capture.undo_unavailable_on_install);
    atomic_replace_project_file(
        &project_root,
        &large_path,
        large_capture.observed_hash.as_ref(),
        Some(&b"large after"[..]),
    )
    .unwrap();
    store
        .mark_project_mutation_undo_unavailable(project, run.run, owner, 1)
        .unwrap();

    assert_eq!(
        std::fs::read(project_root.join("sibling.txt")).unwrap(),
        b"sibling after"
    );
    assert_eq!(
        std::fs::read(project_root.join("large.txt")).unwrap(),
        b"large after"
    );
    assert_no_round_snapshots(&store, project, run.run, owner, 1);
    assert_eq!(
        store
            .project_mutation_rounds_for_undo(project, owner)
            .unwrap(),
        Vec::new()
    );
    finish_run_without_attempt(&store, run.run, owner);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "The regression proves a conflicting write preserves the previously installed undo snapshot."
)]
fn rejected_conflicting_write_preserves_prior_installed_undo_snapshot() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("small.txt"), b"small before").unwrap();
    std::fs::write(project_root.join("large.txt"), b"large before").unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let run = create_project_and_run(&store, owner, project);
    let small_path = ProjectRelativePath::new("small.txt").unwrap();
    store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &small_path)
        .unwrap();
    let small_after_hash = atomic_replace_project_file(
        &project_root,
        &small_path,
        Some(&ContentHash::sha256(b"small before")),
        Some(&b"small after"[..]),
    )
    .unwrap()
    .unwrap();
    store
        .complete_project_mutation_snapshot(
            project,
            run.run,
            owner,
            1,
            &small_path,
            &small_after_hash,
        )
        .unwrap();

    let large_path = ProjectRelativePath::new("large.txt").unwrap();
    let large_capture = store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &large_path)
        .unwrap();
    assert!(large_capture.snapshot_available);
    let snapshots = store
        .project_mutation_snapshots(project, run.run, owner, 1)
        .unwrap();
    assert_eq!(snapshots.len(), 2);
    assert!(snapshots.iter().any(|snapshot| {
        snapshot.path == large_path.as_str()
            && snapshot.state == ProjectMutationSnapshotState::Pending
    }));
    assert!(snapshots.iter().any(|snapshot| {
        snapshot.path == small_path.as_str()
            && snapshot.state == ProjectMutationSnapshotState::Installed
    }));
    std::fs::write(project_root.join("large.txt"), b"human edit").unwrap();
    assert_eq!(
        atomic_replace_project_file(
            &project_root,
            &large_path,
            large_capture.observed_hash.as_ref(),
            Some(&b"replacement"[..]),
        ),
        Err(ProjectFileWriteError::Conflict)
    );
    store
        .discard_project_mutation_capture(project, run.run, owner, 1, large_path.as_str())
        .unwrap();
    let snapshots = store
        .project_mutation_snapshots(project, run.run, owner, 1)
        .unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].path, small_path.as_str());
    assert_eq!(snapshots[0].state, ProjectMutationSnapshotState::Installed);
    finish_run_without_attempt(&store, run.run, owner);
}

#[test]
fn rejected_conflicting_write_allows_empty_round_cleanup() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("large.txt"), b"large before").unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let run = create_project_and_run(&store, owner, project);
    let path = ProjectRelativePath::new("large.txt").unwrap();
    let capture = store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &path)
        .unwrap();
    assert!(capture.snapshot_available);
    std::fs::write(project_root.join("large.txt"), b"concurrent human edit").unwrap();
    assert_eq!(
        atomic_replace_project_file(
            &project_root,
            &path,
            capture.observed_hash.as_ref(),
            Some(&b"replacement"[..]),
        ),
        Err(ProjectFileWriteError::Conflict)
    );

    store
        .discard_project_mutation_capture(project, run.run, owner, 1, path.as_str())
        .unwrap();
    assert_eq!(
        store
            .project_mutation_rounds_for_undo(project, owner)
            .unwrap(),
        Vec::new()
    );
    finish_run_without_attempt(&store, run.run, owner);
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
    let run = create_project_and_run(&store, owner, project);
    let path = ProjectRelativePath::new("remove.txt").unwrap();
    store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &path)
        .unwrap();
    std::fs::remove_file(project_root.join("remove.txt")).unwrap();

    store
        .complete_project_mutation_snapshots(
            project,
            run.run,
            owner,
            1,
            &[ProjectMutationAfterImage {
                snapshot_key: path.as_str().to_owned(),
                after_hash: None,
            }],
        )
        .unwrap();

    let snapshots = store
        .project_mutation_snapshots(project, run.run, owner, 1)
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
    let run = create_project_and_run(&store, owner, project);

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
            )
            .unwrap();
        std::fs::write(project_root.join("notes.txt"), after).unwrap();
    }
    store
        .finish_run(run.run, RunState::Completed, owner, None)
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

#[test]
fn failed_write_leaves_the_original_file_untouched() {
    struct FailingReader;
    impl std::io::Read for FailingReader {
        fn read(&mut self, _buffer: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }
    }

    let directory = TempDir::new().unwrap();
    std::fs::write(directory.path().join("notes.txt"), b"original").unwrap();

    let result = atomic_replace_project_file(
        directory.path(),
        &ProjectRelativePath::new("notes.txt").unwrap(),
        Some(&ContentHash::sha256(b"original")),
        Some(FailingReader),
    );

    assert_eq!(result, Err(ProjectFileWriteError::Io));
    assert_eq!(
        std::fs::read(directory.path().join("notes.txt")).unwrap(),
        b"original"
    );
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[test]
fn external_snapshot_target_round_trips_and_unknown_versions_fail_closed() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    let external_root = directory.path().join("outside");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&external_root).unwrap();
    let target_path = external_root.join("notes.txt");
    std::fs::write(&target_path, b"before").unwrap();
    let target = mutation_target(&target_path, &target_path.to_string_lossy());
    let store_path = directory.path().join("hull.sqlite3");
    let store = Store::open(&store_path).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let run = create_project_and_run(&store, owner, project);

    let capture = store
        .capture_project_mutation_before_target(&project_root, project, run.run, owner, 1, &target)
        .unwrap();
    let snapshot_key = capture.snapshot_key.clone().unwrap();
    std::fs::write(&target_path, b"after").unwrap();
    store
        .complete_project_mutation_snapshots(
            project,
            run.run,
            owner,
            1,
            &[ProjectMutationAfterImage {
                snapshot_key: snapshot_key.clone(),
                after_hash: Some(ContentHash::sha256(b"after")),
            }],
        )
        .unwrap();
    let rounds = store
        .project_mutation_rounds_for_undo(project, owner)
        .unwrap();
    let round = rounds.first().unwrap();
    let snapshots = store.project_mutation_snapshots_for_undo(round).unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].path, target.display_path);
    assert_eq!(snapshots[0].snapshot_key, snapshot_key);
    assert!(snapshots[0].snapshot_key.starts_with("v1:"));
    assert_eq!(snapshots[0].absolute_path, target.absolute_path);
    assert_eq!(snapshots[0].identity, Some(target.identity));
    assert!(snapshots[0].recorded_relative_path.is_none());

    let connection = rusqlite::Connection::open(store_path).unwrap();
    connection
        .execute("UPDATE project_mutation_snapshots SET path='v2:{}'", [])
        .unwrap();
    assert!(matches!(
        store.project_mutation_snapshots_for_undo(round),
        Err(StoreError::MalformedRecord)
    ));
}

#[test]
fn recorded_project_relative_paths_remain_bound_to_their_root() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let target_path = project_root.join("notes.txt");
    std::fs::write(&target_path, b"before").unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let run = create_project_and_run(&store, owner, project);
    let path = ProjectRelativePath::new("notes.txt").unwrap();

    let capture = store
        .capture_project_mutation_before(&project_root, project, run.run, owner, 1, &path)
        .unwrap();
    std::fs::write(&target_path, b"after").unwrap();
    store
        .complete_project_mutation_snapshots(
            project,
            run.run,
            owner,
            1,
            &[ProjectMutationAfterImage {
                snapshot_key: capture.snapshot_key.unwrap(),
                after_hash: Some(ContentHash::sha256(b"after")),
            }],
        )
        .unwrap();
    let rounds = store
        .project_mutation_rounds_for_undo(project, owner)
        .unwrap();
    let snapshots = store
        .project_mutation_snapshots_for_undo(rounds.first().unwrap())
        .unwrap();

    assert_eq!(snapshots[0].path, "notes.txt");
    assert_eq!(
        snapshots[0].absolute_path,
        std::fs::canonicalize(&project_root)
            .unwrap()
            .join("notes.txt")
    );
    assert_eq!(snapshots[0].recorded_relative_path, Some(path));
    assert!(snapshots[0].identity.is_none());
}
