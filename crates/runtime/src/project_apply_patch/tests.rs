use super::{
    ApplyPatchError, PlannedFileChange, read_project_file, restore_project_mutation_snapshots,
    validate_patch,
};
use hull_core::{ContentHash, ProjectId, ProjectRelativePath, RunId, SeatId, ToolOutcome};
use hull_store::{ProjectMutationSnapshot, ProjectMutationSnapshotState};
use std::collections::BTreeMap;
use tempfile::TempDir;

fn path(value: &str) -> ProjectRelativePath {
    ProjectRelativePath::new(value.to_owned()).unwrap()
}

#[tokio::test]
async fn undo_restores_clean_paths_and_reports_conflicts_per_path() {
    let temporary = TempDir::new().unwrap();
    let root = temporary.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("clean.txt"), b"after").unwrap();
    std::fs::write(root.join("conflict.txt"), b"later user edit").unwrap();
    std::fs::write(root.join("created.txt"), b"created").unwrap();
    let root_identity = std::fs::canonicalize(&root)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let run = RunId::new();
    let snapshot =
        |name: &str, before: Option<&[u8]>, after: Option<&[u8]>| ProjectMutationSnapshot {
            project,
            seat,
            run,
            tool_round: 1,
            root_identity: root_identity.clone(),
            path: path(name),
            before_exists: before.is_some(),
            before_bytes: before.map(<[u8]>::to_vec),
            before_hash: before.map(ContentHash::sha256),
            after_hash: after.map(ContentHash::sha256),
            state: ProjectMutationSnapshotState::Installed,
        };
    let mut other_root = snapshot("other-root.txt", Some(b"before"), Some(b"after"));
    other_root.root_identity = "another-project-folder".to_owned();
    let snapshots = vec![
        snapshot("clean.txt", Some(b"before"), Some(b"after")),
        snapshot("conflict.txt", Some(b"old"), Some(b"written")),
        snapshot("created.txt", None, Some(b"created")),
        snapshot("deleted.txt", Some(b"deleted before"), None),
        other_root,
    ];

    let report = restore_project_mutation_snapshots(root.clone(), snapshots)
        .await
        .unwrap();

    assert_eq!(report.restored_paths.len(), 3);
    assert_eq!(report.conflicts.len(), 2);
    assert_eq!(report.conflicts[0].path, path("conflict.txt"));
    assert_eq!(
        report.conflicts[0].reason,
        "file changed since this undo was saved"
    );
    assert_eq!(report.conflicts[1].path, path("other-root.txt"));
    assert_eq!(
        report.conflicts[1].reason,
        "project folder changed since this undo was saved"
    );
    assert_eq!(std::fs::read(root.join("clean.txt")).unwrap(), b"before");
    assert_eq!(
        std::fs::read(root.join("conflict.txt")).unwrap(),
        b"later user edit"
    );
    assert!(!root.join("created.txt").exists());
    assert_eq!(
        std::fs::read(root.join("deleted.txt")).unwrap(),
        b"deleted before"
    );
}

#[test]
fn validates_all_files_before_returning_any_changes() {
    let files = BTreeMap::from([
        ("a.txt".to_owned(), b"alpha\nbeta\n".to_vec()),
        ("b.txt".to_owned(), b"one\ntwo\n".to_vec()),
    ]);
    let patch = "*** Begin Patch\n*** Update File: a.txt\n@@\n alpha\n-beta\n+BETA\n*** Update File: b.txt\n@@\n missing\n+replacement\n*** End Patch";

    let result = validate_patch(patch, |file| Ok(files.get(file.as_str()).cloned()));

    assert_eq!(result, Err(ApplyPatchError::InvalidContext));
    assert_eq!(files["a.txt"], b"alpha\nbeta\n");
}

#[test]
fn applies_context_hunks_and_preserves_crlf_and_final_newline() {
    let original = b"first\r\nsecond\r\nthird\r\n".to_vec();
    let patch =
        "*** Begin Patch\n*** Update File: note.txt\n@@\n second\n-third\n+THIRD\n*** End Patch";

    let changes = validate_patch(patch, |_| Ok(Some(original.clone()))).unwrap();

    assert_eq!(
        changes,
        vec![PlannedFileChange {
            path: path("note.txt"),
            before: Some(original),
            after: Some(b"first\r\nsecond\r\nTHIRD\r\n".to_vec()),
        }]
    );
}

#[test]
fn updating_a_hunk_preserves_each_context_lines_original_ending() {
    let original = b"first\r\nsecond\nthird\r\n".to_vec();
    let patch = "*** Begin Patch\n*** Update File: note.txt\n@@\n first\n-second\n+changed\n third\n*** End Patch";

    let changes = validate_patch(patch, |_| Ok(Some(original.clone()))).unwrap();

    assert_eq!(
        changes[0].after.as_deref(),
        Some(&b"first\r\nchanged\nthird\r\n"[..])
    );
}

#[test]
fn section_context_selects_the_intended_hunk_and_keeps_mixed_endings() {
    let original = b"fn first() {\r\n  target\n}\r\nfn second() {\r\n  target\r\n}\r\n".to_vec();
    let patch = "*** Begin Patch\n*** Update File: note.txt\n@@ fn second() {\n-  target\n+  changed\n*** End Patch";

    let changes = validate_patch(patch, |_| Ok(Some(original.clone()))).unwrap();

    assert_eq!(
        changes[0].after.as_deref(),
        Some(&b"fn first() {\r\n  target\n}\r\nfn second() {\r\n  changed\r\n}\r\n"[..])
    );
}

#[test]
fn adds_and_deletes_files_and_rejects_duplicate_paths() {
    let add = "*** Begin Patch\n*** Add File: new.txt\n+hello\n*** End Patch";
    let added = validate_patch(add, |_| Ok(None)).unwrap();
    assert_eq!(added[0].after.as_deref(), Some(&b"hello\n"[..]));

    let delete = "*** Begin Patch\n*** Delete File: old.txt\n*** End Patch";
    let deleted = validate_patch(delete, |_| Ok(Some(b"old\n".to_vec()))).unwrap();
    assert!(deleted[0].after.is_none());

    let duplicate =
        "*** Begin Patch\n*** Delete File: old.txt\n*** Delete File: old.txt\n*** End Patch";
    assert_eq!(
        validate_patch(duplicate, |_| Ok(Some(b"old\n".to_vec()))),
        Err(ApplyPatchError::DuplicatePath)
    );
}

#[test]
fn patch_rejects_paths_outside_the_project_root() {
    let patch = "*** Begin Patch\n*** Add File: ../outside.txt\n+blocked\n*** End Patch";

    assert_eq!(
        validate_patch(patch, |_| panic!(
            "invalid paths must be rejected before file reads"
        )),
        Err(ApplyPatchError::InvalidPath)
    );
}

#[test]
fn add_to_missing_parent_reports_the_missing_directory() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let patch = "*** Begin Patch\n*** Add File: new/nested/file.txt\n+content\n*** End Patch";

    let error = validate_patch(patch, |path| read_project_file(root, path)).unwrap_err();

    assert_eq!(
        error,
        ApplyPatchError::MissingParentDirectory,
        "nested Add failures should explain that the parent directory is absent"
    );
    assert_eq!(
        error.to_string(),
        "patch target's parent directory does not exist"
    );
}

#[cfg(unix)]
#[test]
fn project_file_reads_reject_symlink_targets() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let outside = directory.path().join("outside.txt");
    std::fs::write(&outside, b"outside\n").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("linked.txt")).unwrap();

    assert_eq!(
        read_project_file(&root, &path("linked.txt")),
        Err(ApplyPatchError::InvalidPath)
    );
}

#[test]
fn partial_install_failure_identifies_changed_and_uninstalled_files() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    std::fs::write(root.join("changed.txt"), b"before").unwrap();
    std::fs::write(root.join("conflict.txt"), b"external edit").unwrap();
    let changes = vec![
        PlannedFileChange {
            path: path("changed.txt"),
            before: Some(b"before".to_vec()),
            after: Some(b"after".to_vec()),
        },
        PlannedFileChange {
            path: path("conflict.txt"),
            before: Some(b"expected".to_vec()),
            after: Some(b"patched".to_vec()),
        },
        PlannedFileChange {
            path: path("not-installed.txt"),
            before: None,
            after: Some(b"new".to_vec()),
        },
    ];

    let outcome = super::apply_changes(root, &changes, || false).unwrap_err();

    let ToolOutcome::Error { code, message } = outcome else {
        panic!("a conflict during installation should be an error");
    };
    assert_eq!(code, "patch_conflict");
    assert!(message.contains("conflict.txt"));
    assert!(message.contains("confirmed installed files: changed.txt"));
    assert!(message.contains("Inspect the affected files before retrying"));
    assert_eq!(std::fs::read(root.join("changed.txt")).unwrap(), b"after");
    assert_eq!(
        std::fs::read(root.join("conflict.txt")).unwrap(),
        b"external edit"
    );
    assert!(!root.join("not-installed.txt").exists());
}

#[test]
fn patch_and_new_file_can_exceed_eight_mibibytes() {
    let line = "x".repeat(8 * 1024 * 1024 + 1);
    let patch = format!("*** Begin Patch\n*** Add File: large.txt\n+{line}\n*** End Patch");

    let changes = validate_patch(&patch, |_| Ok(None)).unwrap();

    assert_eq!(changes[0].after.as_ref().unwrap().len(), line.len() + 1);
    assert!(patch.len() > 8 * 1024 * 1024);
}

#[test]
fn uncertain_patch_reporting_never_claims_the_uncertain_target_was_unchanged() {
    for applied in [Vec::new(), vec![path("confirmed.txt")]] {
        let message = super::partial_patch_message(
            "installation outcome for uncertain.txt is unknown",
            &applied,
        );
        assert!(message.contains("installation outcome for uncertain.txt is unknown"));
        assert!(!message.contains("no files changed"));
        assert!(!message.contains("were not installed"));
        assert!(message.contains(if applied.is_empty() {
            "confirmed installed files: none"
        } else {
            "confirmed installed files: confirmed.txt"
        }));
    }
}
