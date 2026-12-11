use super::{ApplyPatchError, PlannedFileChange, validate_patch};
use hull_core::ToolOutcome;
use std::collections::BTreeMap;
use tempfile::TempDir;

#[test]
fn validates_all_files_before_returning_any_changes() {
    let files = BTreeMap::from([
        ("a.txt".to_owned(), b"alpha\nbeta\n".to_vec()),
        ("b.txt".to_owned(), b"one\ntwo\n".to_vec()),
    ]);
    let patch = "*** Begin Patch\n*** Update File: a.txt\n@@\n alpha\n-beta\n+BETA\n*** Update File: b.txt\n@@\n missing\n+replacement\n*** End Patch";

    let result = validate_patch(patch, |file| Ok(files.get(file).cloned()));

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
            path: "note.txt".to_owned(),
            before: Some(original),
            after: Some(b"first\r\nsecond\r\nTHIRD\r\n".to_vec()),
        }]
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
fn partial_install_failure_identifies_changed_and_uninstalled_files() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    std::fs::write(root.join("changed.txt"), b"before").unwrap();
    std::fs::write(root.join("conflict.txt"), b"external edit").unwrap();
    let changes = vec![
        PlannedFileChange {
            path: "changed.txt".to_owned(),
            before: Some(b"before".to_vec()),
            after: Some(b"after".to_vec()),
        },
        PlannedFileChange {
            path: "conflict.txt".to_owned(),
            before: Some(b"expected".to_vec()),
            after: Some(b"patched".to_vec()),
        },
        PlannedFileChange {
            path: "not-installed.txt".to_owned(),
            before: None,
            after: Some(b"new".to_vec()),
        },
    ];

    let outcome = super::apply_changes(&std::fs::canonicalize(root).unwrap(), &changes, || false)
        .unwrap_err();

    let ToolOutcome::Error { code, message } = outcome else {
        panic!("a conflict during installation should be an error");
    };
    assert_eq!(code, "patch_conflict");
    assert!(message.contains("conflict.txt"));
    assert!(message.contains("files changed before stopping: changed.txt"));
    assert!(message.contains("Files not listed here were not installed"));
    assert!(message.contains("inspect the changed files before retrying"));
    assert_eq!(std::fs::read(root.join("changed.txt")).unwrap(), b"after");
    assert_eq!(
        std::fs::read(root.join("conflict.txt")).unwrap(),
        b"external edit"
    );
    assert!(!root.join("not-installed.txt").exists());
}

#[cfg(windows)]
#[test]
fn native_patch_refuses_stale_delete_and_keeps_the_current_bytes() {
    let directory = TempDir::new().unwrap();
    let root = std::fs::canonicalize(directory.path()).unwrap();
    let path = root.join("delete.txt");
    std::fs::write(&path, b"external revision\r\n").unwrap();
    let mut change = PlannedFileChange {
        path: "delete.txt".to_owned(),
        before: Some(b"earlier revision\r\n".to_vec()),
        after: None,
    };
    assert!(matches!(
        super::apply_changes(&root, std::slice::from_ref(&change), || false),
        Err(ToolOutcome::Error { code, .. }) if code == "patch_conflict"
    ));
    assert_eq!(std::fs::read(&path).unwrap(), b"external revision\r\n");
    change.before = Some(b"external revision\r\n".to_vec());
    assert_eq!(
        super::apply_changes(&root, &[change], || false).unwrap(),
        ["delete.txt"]
    );
    assert!(!path.exists());
}

#[cfg(windows)]
#[tokio::test]
async fn native_patch_rejects_duplicate_missing_case_aliases_before_creation() {
    let directory = TempDir::new().unwrap();
    let root = std::fs::canonicalize(directory.path()).unwrap();
    let bound = std::sync::Arc::new(super::BoundProjectRoot::open(root.clone()).unwrap());
    let patch = "*** Begin Patch\n*** Add File: Résumé.txt\n+first\n*** Add File: RÉSUMÉ.TXT\n+second\n*** End Patch";
    assert!(matches!(
        super::validate_project_patch(vec![bound], patch.into(), Default::default()).await,
        Err(ToolOutcome::Error { code, message }) if code == "invalid_patch" && message.contains("more than once")
    ));
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
}

#[cfg(windows)]
#[test]
fn native_patch_anchors_absolute_paths_to_registered_folders() {
    let directory = TempDir::new().unwrap();
    let primary = directory.path().join("app");
    let added = directory.path().join("api");
    let outside = directory.path().join("outside");
    for path in [&primary, &added, &outside] {
        std::fs::create_dir(path).unwrap();
    }
    std::fs::create_dir(added.join("src")).unwrap();
    std::fs::write(added.join("src/note.txt"), b"api").unwrap();
    let roots = [&primary, &added]
        .into_iter()
        .map(|path| {
            std::sync::Arc::new(
                super::BoundProjectRoot::open(std::fs::canonicalize(path).unwrap()).unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let note = roots[1].path().join("src/note.txt");
    assert_eq!(
        super::read_project_file_in_roots(&roots, note.to_str().unwrap())
            .unwrap()
            .1,
        Some(b"api".to_vec())
    );
    assert!(matches!(
        super::read_project_file_in_roots(&roots, outside.join("note.txt").to_str().unwrap()),
        Err(ApplyPatchError::InvalidPath)
    ));
    assert!(matches!(
        super::read_project_file_in_roots(
            &roots,
            roots[1]
                .path()
                .join("../outside/note.txt")
                .to_str()
                .unwrap()
        ),
        Err(ApplyPatchError::InvalidPath)
    ));
}

#[test]
fn patch_and_new_file_can_exceed_eight_mibibytes() {
    let line = "x".repeat(8 * 1024 * 1024 + 1);
    let patch = format!("*** Begin Patch\n*** Add File: large.txt\n+{line}\n*** End Patch");

    let changes = validate_patch(&patch, |_| Ok(None)).unwrap();

    assert_eq!(changes[0].after.as_ref().unwrap().len(), line.len() + 1);
    assert!(patch.len() > 8 * 1024 * 1024);
}
