//! A project capability pins the directory used by descriptor-relative operations.
use crate::{Runtime, RuntimeError};
use hull_core::{ProjectId, ProjectRelativePath};
use std::{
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
use tokio::sync::OnceCell;

const STARTUP_ROOT_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RootHealth {
    Missing,
    Unavailable,
    Unknown,
}

/// Observes whether the registered path can be opened as a directory.
///
/// # Errors
/// Distinguishes missing paths, unavailable directories and failed observations.
pub async fn canonical_project_root(root: PathBuf) -> Result<PathBuf, RootHealth> {
    tokio::task::spawn_blocking(move || {
        let canonical = match std::fs::canonicalize(root) {
            Ok(root) => root,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(RootHealth::Missing);
            }
            Err(_) => return Err(RootHealth::Unavailable),
        };
        if !canonical.is_dir() || std::fs::read_dir(&canonical).is_err() {
            return Err(RootHealth::Unavailable);
        }
        Ok(canonical)
    })
    .await
    .map_err(|_| RootHealth::Unknown)?
}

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

/// A saved project folder and the directory pinned for it. Opening it can wait on a macOS folder
/// permission prompt, so only work on this project waits for it.
pub(crate) struct PinnedRoot {
    path: PathBuf,
    opened: OnceCell<Option<Arc<BoundProjectRoot>>>,
}

impl PinnedRoot {
    pub(crate) fn bound(root: Arc<BoundProjectRoot>) -> Arc<Self> {
        Arc::new(Self {
            path: root.path.clone(),
            opened: OnceCell::new_with(Some(Some(root))),
        })
    }

    fn saved(path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            path,
            opened: OnceCell::new(),
        })
    }

    /// Whether the folder was tried and could not be opened.
    fn failed(&self) -> bool {
        matches!(self.opened.get(), Some(None))
    }

    /// Opens the folder once; None when it could not be opened.
    async fn open(&self) -> Option<Arc<BoundProjectRoot>> {
        self.opened
            .get_or_init(|| async {
                let path = self.path.clone();
                tokio::task::spawn_blocking(move || BoundProjectRoot::open(path).ok().map(Arc::new))
                    .await
                    .ok()
                    .flatten()
            })
            .await
            .clone()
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

/// The canonical UTF-8 directory a user chose.
fn chosen_folder(folder: PathBuf) -> Result<PathBuf, RuntimeError> {
    let canonical = std::fs::canonicalize(folder).map_err(|_| RuntimeError::InvalidProjectRoot)?;
    if !canonical.is_dir() || canonical.to_str().is_none() {
        return Err(RuntimeError::InvalidProjectRoot);
    }
    Ok(canonical)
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
    /// Reads and validates a project's saved root without loading its team.
    pub(crate) async fn project_root_path(
        &self,
        project: ProjectId,
    ) -> Result<PathBuf, RuntimeError> {
        let root = self
            .store_call(move |store| store.project_root(project))
            .await?;
        self.blocking_call(move || {
            hull_store::validate_project_root(&root)
                .map_err(|_| RuntimeError::ProjectRootChanged)?;
            Ok(root)
        })
        .await
    }

    /// Pins saved project roots before accepting work from a synchronously constructed Runtime,
    /// returning once every folder has opened or failed to. Unavailable roots remain unavailable
    /// for this Runtime lifetime rather than being silently rebound on first use.
    ///
    /// # Errors
    /// Returns an error if the saved project list cannot be read.
    pub async fn pin_project_roots(&self) -> Result<(), RuntimeError> {
        for opening in self.start_pinning_project_roots().await? {
            // A worker that stopped leaves its folder to the next caller.
            opening.await.ok();
        }
        Ok(())
    }

    /// Pins saved project roots during startup. A folder still waiting on a macOS permission
    /// prompt carries on in the background, so only its own project waits for it.
    pub(crate) async fn pin_project_roots_at_startup(&self) -> Result<(), RuntimeError> {
        let opening = self.start_pinning_project_roots().await?;
        // Long enough that an ordinary folder is pinned before any work is accepted.
        tokio::time::timeout(STARTUP_ROOT_WAIT, futures_util::future::join_all(opening))
            .await
            .ok();
        Ok(())
    }

    async fn start_pinning_project_roots(
        &self,
    ) -> Result<Vec<tokio::task::JoinHandle<()>>, RuntimeError> {
        let paths = self.store_call(|store| saved_root_paths(&store)).await?;
        let mut roots = self
            .inner
            .project_roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(paths
            .into_iter()
            .map(|(project, path)| {
                let pinned = roots
                    .entry(project)
                    .or_insert_with(|| PinnedRoot::saved(path))
                    .clone();
                tokio::spawn(async move {
                    pinned.open().await;
                })
            })
            .collect())
    }

    /// Canonicalizes a folder the user chose and pins it for descriptor-relative operations.
    pub(crate) async fn bind_project_root(
        &self,
        folder: PathBuf,
    ) -> Result<Arc<BoundProjectRoot>, RuntimeError> {
        self.blocking_call(move || BoundProjectRoot::open(chosen_folder(folder)?).map(Arc::new))
            .await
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
        if let Some(pinned) = cached {
            let root = pinned
                .open()
                .await
                .ok_or(RuntimeError::ProjectRootChanged)?;
            let saved = root.clone();
            self.blocking_call(move || saved.verify_current()).await?;
            return Ok(root);
        }
        Err(RuntimeError::ProjectRootChanged)
    }

    /// Points a project at a folder the user chose, keeping its identity and history.
    /// Seat working directories are project-relative, so they follow the new root.
    ///
    /// # Errors
    /// Returns an error if the folder is not a directory, another project uses it, or the
    /// Store cannot save the change.
    pub async fn relocate_project_root(
        &self,
        project: ProjectId,
        folder: PathBuf,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let bound = self.bind_project_root(folder).await?;
        let registration = self
            .project_context_registration_gate(project)
            .await
            .acquire_owned()
            .await
            .map_err(|_| RuntimeError::ShuttingDown)?;
        let inner = self.inner.clone();
        self.store_change(None, None, move |store| {
            // Finish rebinding before another registration or relocation, even if the caller leaves.
            let _registration = registration;
            store.set_project_root(project, bound.path())?;
            inner
                .project_roots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(project, PinnedRoot::bound(bound));
            inner
                .project_host_contexts
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&project);
            Ok(())
        })
        .await
    }

    /// Adds an existing folder to a project under its folder name. Seats reach it by that name.
    ///
    /// # Errors
    /// Returns an error if the folder is not a directory, the project already has a folder with
    /// that name, or the Store cannot save it.
    pub async fn add_project_folder(
        &self,
        project: ProjectId,
        folder: PathBuf,
    ) -> Result<hull_core::ProjectFolder, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let folder = self.blocking_call(move || chosen_folder(folder)).await?;
        self.store_change(Some(project), None, move |store| {
            store.add_project_folder(project, &folder)
        })
        .await
    }

    /// Removes an added folder from a project. Its files are untouched.
    ///
    /// # Errors
    /// Returns an error if the project has no added folder with that name or the Store fails.
    pub async fn remove_project_folder(
        &self,
        project: ProjectId,
        name: String,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change(Some(project), None, move |store| {
            store.remove_project_folder(project, &name)
        })
        .await
    }

    pub(crate) async fn restore_unpinned_project_root(
        &self,
        project: ProjectId,
        observed_root: &Path,
    ) -> Result<(), RuntimeError> {
        let unpinned = self
            .inner
            .project_roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&project)
            .is_some_and(|pinned| pinned.failed());
        if !unpinned {
            return Ok(());
        }
        let saved = self.project_root_path(project).await?;
        if saved != observed_root {
            return Err(RuntimeError::ProjectRootChanged);
        }
        let root = Arc::new(
            self.blocking_call(move || BoundProjectRoot::open(saved))
                .await?,
        );
        let mut roots = self
            .inner
            .project_roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pinned) = roots.get_mut(&project)
            && pinned.failed()
        {
            *pinned = PinnedRoot::bound(root);
        }
        Ok(())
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
            let path = self.project_root_path(project).await?;
            let root = Arc::new(
                self.blocking_call(move || BoundProjectRoot::open(path))
                    .await?,
            );
            self.inner
                .project_roots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(project)
                .or_insert_with(|| PinnedRoot::bound(root));
        }
        self.bound_project_root(project).await
    }
}
