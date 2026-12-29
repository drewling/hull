use super::*;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};

/// Runs a filesystem change before yielding the first byte, in the middle of a write.
#[cfg(unix)]
struct SwapReader<F> {
    swap: Option<F>,
    content: &'static [u8],
}

#[cfg(unix)]
impl<F: FnOnce() -> io::Result<()>> Read for SwapReader<F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if let Some(swap) = self.swap.take() {
            swap()?;
        }
        self.content.read(buffer)
    }
}

#[test]
fn failed_write_leaves_original_and_removes_temporary_file() {
    struct FailedRead;
    impl Read for FailedRead {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("injected read failure"))
        }
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    fs::write(&path, "before").unwrap();
    let target = resolve_project_mutation_target(root.path(), "file", false).unwrap();
    assert_eq!(
        atomic_replace_project_file(
            &target,
            Some(&ContentHash::sha256(b"before")),
            Some(FailedRead)
        ),
        Err(ProjectFileWriteError::Io)
    );
    assert_eq!(fs::read(&path).unwrap(), b"before");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
#[cfg(unix)]
fn replacement_preserves_mode_and_follows_symlink_targets() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let ordinary = root.path().join("ordinary");
    fs::write(&ordinary, "ordinary").unwrap();
    let ordinary_mode = fs::metadata(&ordinary).unwrap().permissions().mode() & 0o777;
    let new_target = resolve_project_mutation_target(root.path(), "new", false).unwrap();
    atomic_replace_project_file(&new_target, None, Some(&b"new"[..])).unwrap();
    assert_eq!(
        fs::metadata(root.path().join("new"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        ordinary_mode
    );

    let path = outside.path().join("script");
    fs::write(&path, "before").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o4751)).unwrap();
    symlink(&path, root.path().join("linked")).unwrap();
    let target = resolve_project_mutation_target(root.path(), "linked", false).unwrap();
    atomic_replace_project_file(
        &target,
        Some(&ContentHash::sha256(b"before")),
        Some(&b"after"[..]),
    )
    .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"after");
    assert!(root.path().join("linked").is_symlink());
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
        0o4751
    );
}

#[test]
#[cfg(unix)]
fn target_identity_resolves_aliases_but_distinguishes_hard_links() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("file");
    fs::write(&file, "content").unwrap();
    symlink(&outside, root.path().join("linked-dir")).unwrap();
    fs::hard_link(&file, outside.path().join("hard-link")).unwrap();
    let direct =
        resolve_project_mutation_target(root.path(), file.to_str().unwrap(), false).unwrap();
    let symlinked = resolve_project_mutation_target(root.path(), "linked-dir/file", false).unwrap();
    let hard_link = resolve_project_mutation_target(
        root.path(),
        outside.path().join("hard-link").to_str().unwrap(),
        false,
    )
    .unwrap();
    assert_eq!(direct.identity, symlinked.identity);
    assert_ne!(direct.identity, hard_link.identity);
    let home = fs::canonicalize(std::env::home_dir().unwrap()).unwrap();
    let in_home =
        resolve_project_mutation_target(root.path(), "~/hull-never-created", false).unwrap();
    assert_eq!(in_home.absolute_path, home.join("hull-never-created"));
}

#[test]
fn delete_requires_the_observed_hash() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    fs::write(&path, "changed").unwrap();
    let target = resolve_project_mutation_target(root.path(), "file", false).unwrap();
    assert_eq!(
        atomic_replace_project_file(
            &target,
            Some(&ContentHash::sha256(b"before")),
            None::<&[u8]>,
        ),
        Err(ProjectFileWriteError::Conflict)
    );
    assert_eq!(fs::read(&path).unwrap(), b"changed");
}

#[test]
#[cfg(unix)]
fn replacement_rejects_a_replaced_temporary_entry() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    let substitute = root.path().join("substitute");
    fs::write(&path, b"before").unwrap();
    fs::write(&substitute, b"substituted").unwrap();
    fs::set_permissions(&substitute, fs::Permissions::from_mode(0o4751)).unwrap();
    let target = resolve_project_mutation_target(root.path(), "file", false).unwrap();
    let swap = || {
        let temporary = fs::read_dir(root.path())?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|extension| extension == "tmp"))
            .ok_or_else(|| io::Error::other("temporary project file missing"))?;
        fs::rename(&substitute, temporary)
    };
    let reader = SwapReader {
        swap: Some(swap),
        content: b"intended",
    };

    let result =
        atomic_replace_project_file(&target, Some(&ContentHash::sha256(b"before")), Some(reader));

    assert_eq!(result, Err(ProjectFileWriteError::Conflict));
    assert_eq!(fs::read(path).unwrap(), b"before");
    let remaining_temporary_entries: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "tmp"))
        .collect();
    assert_eq!(remaining_temporary_entries.len(), 1);
    assert_eq!(
        fs::read(&remaining_temporary_entries[0]).unwrap(),
        b"substituted"
    );
    assert_eq!(
        fs::metadata(&remaining_temporary_entries[0])
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o4751
    );
}

#[test]
#[cfg(unix)]
fn opened_parent_anchors_writes_after_a_symlink_swap() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let parent = root.path().join("parent");
    let moved = root.path().join("moved");
    fs::create_dir(&parent).unwrap();
    fs::write(parent.join("file"), b"before").unwrap();
    fs::write(outside.path().join("file"), b"outside").unwrap();
    let target = resolve_project_mutation_target(root.path(), "parent/file", false).unwrap();
    let swap = || {
        fs::rename(&parent, &moved)?;
        symlink(outside.path(), &parent)
    };
    let reader = SwapReader {
        swap: Some(swap),
        content: b"after",
    };

    let result =
        atomic_replace_project_file(&target, Some(&ContentHash::sha256(b"before")), Some(reader));

    assert_eq!(result, Ok(Some(ContentHash::sha256(b"after"))));
    assert_eq!(fs::read(moved.join("file")).unwrap(), b"after");
    assert_eq!(fs::read(outside.path().join("file")).unwrap(), b"outside");
    assert!(parent.is_symlink());
}

#[test]
#[cfg(unix)]
fn opened_parent_anchors_deletes_after_a_symlink_swap() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let parent_path = root.path().join("parent");
    let moved = root.path().join("moved");
    fs::create_dir(&parent_path).unwrap();
    fs::write(parent_path.join("file"), b"before").unwrap();
    fs::write(outside.path().join("file"), b"outside").unwrap();
    let target = resolve_project_mutation_target(root.path(), "parent/file", false).unwrap();
    let (parent, leaf) = open_target_parent(&target).unwrap();
    fs::rename(&parent_path, &moved).unwrap();
    symlink(outside.path(), &parent_path).unwrap();

    hull_store::replace_in_directory::<&[u8]>(
        &parent,
        &leaf,
        Some(&ContentHash::sha256(b"before")),
        None,
    )
    .unwrap();

    assert!(!moved.join("file").exists());
    assert_eq!(fs::read(outside.path().join("file")).unwrap(), b"outside");
}

#[test]
#[cfg(windows)]
fn mutation_rejects_alternate_stream_paths_before_creating_a_parent() {
    let root = tempfile::tempdir().unwrap();
    let result = resolve_project_mutation_target(root.path(), "created/file:stream", true);
    assert_eq!(result, Err(ProjectFileWriteError::InvalidPath));
    assert!(!root.path().join("created").exists());
}
