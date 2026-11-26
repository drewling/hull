//! A project capability pins the directory used by descriptor-relative operations.
use crate::{Runtime, RuntimeError};
use hull_core::{ProjectId, ProjectRelativePath};
use std::{
    collections::HashMap,
    ffi::CString,
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path, PathBuf},
    sync::Arc,
};

pub(crate) struct BoundProjectRoot {
    path: PathBuf,
    directory: File,
}

impl BoundProjectRoot {
    pub(crate) fn open(path: PathBuf) -> Result<Self, RuntimeError> {
        hull_store::validate_project_root(&path).map_err(|_| RuntimeError::ProjectRootChanged)?;
        let mut directory = File::open("/").map_err(|_| RuntimeError::ProjectRootChanged)?;
        for component in path.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(name) => {
                    let name = CString::new(name.as_bytes())
                        .map_err(|_| RuntimeError::ProjectRootChanged)?;
                    directory = open_directory(&directory, &name, false)
                        .map_err(|_| RuntimeError::ProjectRootChanged)?;
                }
                _ => return Err(RuntimeError::ProjectRootChanged),
            }
        }
        Ok(Self::from_opened(path, directory))
    }

    pub(crate) fn from_opened(path: PathBuf, directory: File) -> Self {
        Self { path, directory }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn verify_current(&self) -> Result<(), RuntimeError> {
        let current = Self::open(self.path.clone())?;
        let expected = self
            .directory
            .metadata()
            .map_err(|_| RuntimeError::ProjectRootChanged)?;
        let actual = current
            .directory
            .metadata()
            .map_err(|_| RuntimeError::ProjectRootChanged)?;
        if (expected.dev(), expected.ino()) != (actual.dev(), actual.ino()) {
            return Err(RuntimeError::ProjectRootChanged);
        }
        Ok(())
    }

    pub(crate) fn directory(&self) -> &File {
        &self.directory
    }

    pub(crate) fn open_parent(
        &self,
        path: &ProjectRelativePath,
        create: bool,
    ) -> io::Result<(File, CString)> {
        let mut directory = self.directory().try_clone()?;
        let mut components = path.as_str().split('/').peekable();
        while let Some(component) = components.next() {
            let name = CString::new(component).map_err(|_| io::ErrorKind::InvalidInput)?;
            if components.peek().is_none() {
                return Ok((directory, name));
            }
            directory = open_directory(&directory, &name, create)?;
        }
        Err(io::ErrorKind::InvalidInput.into())
    }
}

pub(crate) fn file_tool_path_within_root(root: &Path, path: &Path) -> bool {
    file_tool_resolved_path(root, path).is_some()
}

pub(crate) fn file_tool_resolved_path(root: &Path, path: &Path) -> Option<PathBuf> {
    let root = std::fs::canonicalize(root).ok()?;
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let mut existing = candidate.as_path();
    let mut missing = Vec::new();
    loop {
        match std::fs::canonicalize(existing) {
            Ok(mut resolved) if resolved.starts_with(&root) => {
                for component in missing.iter().rev() {
                    resolved.push(component);
                }
                return Some(resolved);
            }
            Ok(_) => return None,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if std::fs::symlink_metadata(existing).is_ok() {
                    return None;
                }
                missing.push(existing.file_name()?);
                existing = existing.parent()?;
            }
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod file_tool_limit_tests {
    use super::file_tool_path_within_root;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    #[test]
    fn bounded_new_parent_rejects_swapped_outside_symlink() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("inside")).unwrap();
        let root = std::fs::canonicalize(root.path()).unwrap();
        let target =
            super::file_tool_resolved_path(&root, Path::new("inside/new/file.txt")).unwrap();
        let relative = hull_core::ProjectRelativePath::new(
            target.strip_prefix(&root).unwrap().to_str().unwrap(),
        )
        .unwrap();
        let bound = super::BoundProjectRoot::open(root.clone()).unwrap();
        std::fs::rename(root.join("inside"), root.join("moved")).unwrap();
        symlink(outside.path(), root.join("inside")).unwrap();
        assert!(bound.open_parent(&relative, true).is_err());
        assert!(!outside.path().join("new").exists());
    }

    #[test]
    fn canonical_existing_ancestor_must_remain_within_the_project() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("inside")).unwrap();
        symlink(root.path().join("inside"), root.path().join("internal")).unwrap();
        symlink(outside.path(), root.path().join("escape")).unwrap();
        symlink(outside.path().join("missing"), root.path().join("dangling")).unwrap();
        assert!(file_tool_path_within_root(
            root.path(),
            Path::new("internal/new/file")
        ));
        assert!(!file_tool_path_within_root(
            root.path(),
            Path::new("escape/new/file")
        ));
        assert!(!file_tool_path_within_root(
            root.path(),
            Path::new("dangling/new/file")
        ));
        assert!(!file_tool_path_within_root(root.path(), outside.path()));
        assert!(!file_tool_path_within_root(
            root.path(),
            Path::new("../outside")
        ));
        assert!(!outside.path().join("new").exists());
    }
}

fn open_directory(parent: &File, name: &CString, create: bool) -> io::Result<File> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: parent owns an open descriptor and name is NUL terminated.
    let mut fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 && create && io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
        // SAFETY: parent owns an open directory descriptor and name is NUL terminated.
        let result = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o777) };
        if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: parent remains open and name is NUL terminated.
        fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    }
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returns a fresh descriptor which File owns from this point.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn saved_root_paths(
    store: &hull_store::Store,
) -> Result<Vec<(ProjectId, PathBuf)>, hull_store::StoreError> {
    let mut roots = Vec::new();
    let mut offset = 0;
    loop {
        let page = store.list_projects(offset, 500)?;
        for project in page.projects {
            roots.push((project.id, project.root));
        }
        match page.next_offset {
            Some(next) => offset = next,
            None => return Ok(roots),
        }
    }
}

impl Runtime {
    /// Pins saved project roots before accepting work from a synchronously constructed Runtime.
    /// Async host constructors call this during startup. Unavailable roots remain unavailable
    /// for this Runtime lifetime rather than being silently rebound on first use.
    ///
    /// # Errors
    /// Returns an error if the saved project list or its blocking worker cannot be read.
    pub async fn pin_project_roots(&self) -> Result<(), RuntimeError> {
        let paths = self.store_call(|store| saved_root_paths(&store)).await?;
        let saved = self
            .blocking_call(move || {
                Ok(paths
                    .into_iter()
                    .map(|(project, path)| {
                        (project, BoundProjectRoot::open(path).ok().map(Arc::new))
                    })
                    .collect::<HashMap<_, _>>())
            })
            .await?;
        let mut roots = self
            .inner
            .project_roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (project, root) in saved {
            roots.entry(project).or_insert(root);
        }
        Ok(())
    }

    pub(crate) async fn bound_project_root(
        &self,
        project: ProjectId,
    ) -> Result<Arc<BoundProjectRoot>, RuntimeError> {
        let cached = self
            .inner
            .project_roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&project)
            .cloned();
        if let Some(root) = cached {
            let root = root.ok_or(RuntimeError::ProjectRootChanged)?;
            let saved = root.clone();
            self.blocking_call(move || saved.verify_current()).await?;
            return Ok(root);
        }
        Err(RuntimeError::ProjectRootChanged)
    }

    pub(crate) async fn pin_registered_project_root(
        &self,
        project: ProjectId,
    ) -> Result<Arc<BoundProjectRoot>, RuntimeError> {
        let registered = self
            .inner
            .project_roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&project);
        if !registered {
            let path = self.project_roster_internal(project, 1).await?.project.root;
            let root = Arc::new(
                self.blocking_call(move || BoundProjectRoot::open(path))
                    .await?,
            );
            self.inner
                .project_roots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(project)
                .or_insert(Some(root));
        }
        self.bound_project_root(project).await
    }
}
