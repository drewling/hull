//! The folders one project spans and how a relative path picks one of them.
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// One folder of a project, named by its last path component.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectFolder {
    pub name: String,
    pub root: PathBuf,
}

impl ProjectFolder {
    /// Names a folder by its last path component, or the whole path for `/`.
    #[must_use]
    pub fn at(root: PathBuf) -> Self {
        let name = root.file_name().map_or_else(
            || root.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        Self { name, root }
    }
}

/// Every folder of one project, the registered root first, with unique names.
///
/// A project with one folder resolves relative paths exactly as before. With several, a relative
/// path whose first component names a folder means that folder, so `api/README.md` and
/// `app/README.md` stay distinct; any other relative path keeps its usual base.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectFolders {
    root: ProjectFolder,
    added: Vec<ProjectFolder>,
}

impl ProjectFolders {
    /// The registered root followed by the added folders in order.
    #[must_use]
    pub fn new(root: PathBuf, added: Vec<ProjectFolder>) -> Self {
        Self {
            root: ProjectFolder::at(root),
            added,
        }
    }

    /// The same folders with the root's files checked out elsewhere, such as a seat's own Git
    /// worktree. The root keeps its name, so folder-prefixed paths still resolve.
    #[must_use]
    pub fn with_root_at(mut self, root: PathBuf) -> Self {
        self.root.root = root;
        self
    }

    /// The registered root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root.root
    }

    /// The folders added beside the registered root, in order.
    #[must_use]
    pub fn added(&self) -> &[ProjectFolder] {
        &self.added
    }

    /// Every folder, the registered root first.
    pub fn folders(&self) -> impl Iterator<Item = &ProjectFolder> {
        std::iter::once(&self.root).chain(&self.added)
    }

    /// Whether paths carry a folder name.
    #[must_use]
    pub fn is_multiple(&self) -> bool {
        !self.added.is_empty()
    }

    /// The folder a relative path names by its first component, with the rest of the path.
    #[must_use]
    pub fn named<'a>(&self, path: &'a Path) -> Option<(&ProjectFolder, &'a Path)> {
        if !self.is_multiple() {
            return None;
        }
        let mut components = path.components();
        let Some(Component::Normal(first)) = components.next() else {
            return None;
        };
        let folder = self
            .folders()
            .find(|folder| first == folder.name.as_str())?;
        Some((folder, components.as_path()))
    }

    /// Resolves `path` against `base`, unless it starts with a folder name.
    #[must_use]
    pub fn resolve(&self, base: &Path, path: &Path) -> PathBuf {
        match self.named(path) {
            Some((folder, rest)) if rest.as_os_str().is_empty() => folder.root.clone(),
            Some((folder, rest)) => folder.root.join(rest),
            None => base.join(path),
        }
    }

    /// The innermost folder containing an absolute path.
    #[must_use]
    pub fn containing(&self, path: &Path) -> Option<&ProjectFolder> {
        self.folders()
            .filter(|folder| path.starts_with(&folder.root))
            .max_by_key(|folder| folder.root.components().count())
    }

    /// The path the project shows for an absolute path: folder-prefixed when there are several.
    #[must_use]
    pub fn display(&self, path: &Path) -> Option<PathBuf> {
        let folder = self.containing(path)?;
        let rest = path.strip_prefix(&folder.root).ok()?;
        Some(match (self.is_multiple(), rest.as_os_str().is_empty()) {
            (true, true) => PathBuf::from(&folder.name),
            (true, false) => Path::new(&folder.name).join(rest),
            (false, _) => rest.to_path_buf(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> ProjectFolders {
        ProjectFolders::new(
            PathBuf::from("/work/app"),
            vec![ProjectFolder::at(PathBuf::from("/repos/api"))],
        )
    }

    #[test]
    fn folder_names_pick_the_folder_a_relative_path_means() {
        let folders = folders();
        let base = Path::new("/work/app/src");
        assert_eq!(
            folders.resolve(base, Path::new("api/README.md")),
            PathBuf::from("/repos/api/README.md")
        );
        assert_eq!(
            folders.resolve(base, Path::new("app/README.md")),
            PathBuf::from("/work/app/README.md")
        );
        assert_eq!(
            folders.resolve(base, Path::new("api")),
            PathBuf::from("/repos/api")
        );
        assert_eq!(
            folders.resolve(base, Path::new("lib.rs")),
            PathBuf::from("/work/app/src/lib.rs")
        );
        assert_eq!(
            folders.display(Path::new("/repos/api/README.md")),
            Some(PathBuf::from("api/README.md"))
        );
        assert_eq!(
            folders.display(Path::new("/repos/api")),
            Some(PathBuf::from("api"))
        );
    }

    #[test]
    fn one_folder_keeps_plain_relative_paths() {
        let folders = ProjectFolders::new(PathBuf::from("/work/app"), Vec::new());
        assert_eq!(
            folders.resolve(Path::new("/work/app"), Path::new("app/README.md")),
            PathBuf::from("/work/app/app/README.md")
        );
        assert_eq!(
            folders.display(Path::new("/work/app/README.md")),
            Some(PathBuf::from("README.md"))
        );
    }
}
