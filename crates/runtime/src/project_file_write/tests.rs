use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

struct ParentSwapReader {
    parent: PathBuf,
    moved: PathBuf,
    outside: PathBuf,
    content: &'static [u8],
    swapped: bool,
}

struct TemporaryEntrySwapReader {
    parent: PathBuf,
    substitute: PathBuf,
    content: &'static [u8],
    swapped: bool,
}

impl Read for TemporaryEntrySwapReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if !self.swapped {
            let temporary = fs::read_dir(&self.parent)?
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .find(|path| {
                    path.file_name().is_some_and(|name| {
                        let name = name.to_string_lossy();
                        name.starts_with(".hull-") && name.ends_with(".tmp")
                    })
                })
                .ok_or_else(|| io::Error::other("temporary project file missing"))?;
            fs::rename(&self.substitute, temporary)?;
            self.swapped = true;
        }
        let count = self.content.len().min(buffer.len());
        if count == 0 {
            return Ok(0);
        }
        let source = self
            .content
            .get(..count)
            .ok_or_else(|| io::Error::other("invalid source range"))?;
        let destination = buffer
            .get_mut(..count)
            .ok_or_else(|| io::Error::other("invalid destination range"))?;
        destination.copy_from_slice(source);
        self.content = self
            .content
            .get(count..)
            .ok_or_else(|| io::Error::other("invalid remaining range"))?;
        Ok(count)
    }
}

impl Read for ParentSwapReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if !self.swapped {
            fs::rename(&self.parent, &self.moved)?;
            symlink(&self.outside, &self.parent)?;
            self.swapped = true;
        }
        let count = self.content.len().min(buffer.len());
        if count == 0 {
            return Ok(0);
        }
        let source = self
            .content
            .get(..count)
            .ok_or_else(|| io::Error::other("invalid source range"))?;
        let destination = buffer
            .get_mut(..count)
            .ok_or_else(|| io::Error::other("invalid destination range"))?;
        destination.copy_from_slice(source);
        self.content = self
            .content
            .get(count..)
            .ok_or_else(|| io::Error::other("invalid remaining range"))?;
        Ok(count)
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
fn replacement_rejects_a_replaced_temporary_entry() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    let substitute = root.path().join("substitute");
    fs::write(&path, b"before").unwrap();
    fs::write(&substitute, b"substituted").unwrap();
    fs::set_permissions(&substitute, fs::Permissions::from_mode(0o4751)).unwrap();
    let target = resolve_project_mutation_target(root.path(), "file", false).unwrap();
    let reader = TemporaryEntrySwapReader {
        parent: root.path().to_path_buf(),
        substitute,
        content: b"intended",
        swapped: false,
    };

    let result =
        atomic_replace_project_file(&target, Some(&ContentHash::sha256(b"before")), Some(reader));

    assert_eq!(result, Err(ProjectFileWriteError::Conflict));
    assert_eq!(fs::read(path).unwrap(), b"before");
    let remaining_temporary_entries: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name().is_some_and(|name| {
                let name = name.to_string_lossy();
                name.starts_with(".hull-") && name.ends_with(".tmp")
            })
        })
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
fn limited_write_rejects_parent_moved_outside_before_open() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("parent")).unwrap();
    fs::write(root.path().join("parent/file"), b"before").unwrap();
    let root_path = fs::canonicalize(root.path()).unwrap();
    let bound = crate::project_root::BoundProjectRoot::open(root_path.clone()).unwrap();
    let target = resolve_project_mutation_target(&root_path, "parent/file", false).unwrap();
    fs::rename(root_path.join("parent"), outside.path().join("moved")).unwrap();
    symlink(outside.path().join("moved"), root_path.join("parent")).unwrap();
    let result = atomic_replace_in_project(
        &bound,
        &target,
        Some(&ContentHash::sha256(b"before")),
        Some(&b"after"[..]),
    );
    assert!(result.is_err());
    assert_eq!(
        fs::read(outside.path().join("moved/file")).unwrap(),
        b"before"
    );
}

#[test]
fn opened_parent_anchors_writes_after_a_symlink_swap() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let parent = root.path().join("parent");
    let moved = root.path().join("moved");
    fs::create_dir(&parent).unwrap();
    fs::write(parent.join("file"), b"before").unwrap();
    fs::write(outside.path().join("file"), b"outside").unwrap();
    let target = resolve_project_mutation_target(root.path(), "parent/file", false).unwrap();
    let reader = ParentSwapReader {
        parent: parent.clone(),
        moved: moved.clone(),
        outside: outside.path().to_path_buf(),
        content: b"after",
        swapped: false,
    };

    let result =
        atomic_replace_project_file(&target, Some(&ContentHash::sha256(b"before")), Some(reader));

    assert_eq!(result, Ok(Some(ContentHash::sha256(b"after"))));
    assert_eq!(fs::read(moved.join("file")).unwrap(), b"after");
    assert_eq!(fs::read(outside.path().join("file")).unwrap(), b"outside");
    assert!(parent.is_symlink());
}

#[test]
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

    delete_file_at(&parent, &leaf, &ContentHash::sha256(b"before")).unwrap();

    assert!(!moved.join("file").exists());
    assert_eq!(fs::read(outside.path().join("file")).unwrap(), b"outside");
}
