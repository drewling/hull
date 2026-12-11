use super::BoundProjectRoot;
use crate::RuntimeError;
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use hull_core::{ContentHash, ProjectRelativePath};
use std::{
    fs::{File, Metadata},
    io,
    os::windows::{fs::MetadataExt, io::AsRawHandle},
    path::{Component, Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
};

mod create;
pub(crate) use create::{discard_unpublished_entry, publish_new_entry, valid_file_component};
pub(crate) mod patch;
mod windows_claim_identity;
pub(crate) use windows_claim_identity::WindowsClaimIdentity;

impl BoundProjectRoot {
    pub(crate) fn open(path: PathBuf) -> Result<Self, RuntimeError> {
        hull_store::validate_project_root(&path).map_err(|_| RuntimeError::ProjectRootChanged)?;
        let mut ancestors =
            open_project_path(&path).map_err(|_| RuntimeError::ProjectRootChanged)?;
        let directory = ancestors.pop().ok_or(RuntimeError::ProjectRootChanged)?;
        Ok(Self::from_opened(path, directory.into_std_file()))
    }

    pub(crate) fn verify_current(&self) -> Result<(), RuntimeError> {
        let current = Self::open(self.path().to_owned())?;
        let expected =
            file_identity(self.directory()).map_err(|_| RuntimeError::ProjectRootChanged)?;
        let actual =
            file_identity(current.directory()).map_err(|_| RuntimeError::ProjectRootChanged)?;
        if expected == actual {
            Ok(())
        } else {
            Err(RuntimeError::ProjectRootChanged)
        }
    }

    pub(crate) fn create_file(&self, path: &ProjectRelativePath, content: &[u8]) -> io::Result<()> {
        let (ancestors, leaf) = open_parent(self.verified_ancestors()?, path, true)?;
        let parent = ancestors.last().ok_or(io::ErrorKind::InvalidInput)?;
        create::create_file(&parent.try_clone()?.into_std_file(), leaf, content)
    }

    pub(crate) fn existing_file_claim_identity(
        &self,
        path: &ProjectRelativePath,
    ) -> io::Result<WindowsClaimIdentity> {
        let (ancestors, leaf) = open_parent(self.verified_ancestors()?, path, false)?;
        let parent = ancestors.last().ok_or(io::ErrorKind::InvalidInput)?;
        entry_identity(parent, leaf)
    }

    /// Replaces an existing project file only when its bytes match the supplied hash.
    /// All parent handles stay pinned through the same-parent atomic rename.
    pub(crate) fn replace_file(
        &self,
        path: &ProjectRelativePath,
        identity: &WindowsClaimIdentity,
        expected: &ContentHash,
        content: &[u8],
    ) -> io::Result<bool> {
        let (ancestors, leaf) = open_parent(self.verified_ancestors()?, path, false)?;
        let parent = ancestors.last().ok_or(io::ErrorKind::InvalidInput)?;
        if entry_identity(parent, leaf)? != *identity {
            return Ok(false);
        }
        create::replace_file(
            &parent.try_clone()?.into_std_file(),
            &identity.canonical_leaf,
            expected,
            content,
        )
    }

    /// Deletes a file relative to its pinned parent after checking its identity and content.
    pub(crate) fn delete_file_matching(
        &self,
        path: &ProjectRelativePath,
        expected: &ContentHash,
    ) -> io::Result<bool> {
        let (ancestors, leaf) = open_parent(self.verified_ancestors()?, path, false)?;
        let parent = ancestors.last().ok_or(io::ErrorKind::InvalidInput)?;
        let identity = entry_identity(parent, leaf)?;
        create::delete_expected(parent, &identity, expected)
    }

    /// Streams a staged edit through the existing guarded native replacement.
    pub(crate) fn replace_file_from_reader<R: io::Read>(
        &self,
        path: &ProjectRelativePath,
        identity: &WindowsClaimIdentity,
        expected: &ContentHash,
        content: &mut R,
    ) -> io::Result<Option<ContentHash>> {
        let (ancestors, leaf) = open_parent(self.verified_ancestors()?, path, false)?;
        let parent = ancestors.last().ok_or(io::ErrorKind::InvalidInput)?;
        if entry_identity(parent, leaf)? != *identity {
            return Ok(None);
        }
        create::replace_file_from_reader(
            &parent.try_clone()?.into_std_file(),
            &identity.canonical_leaf,
            expected,
            content,
        )
    }

    fn verified_ancestors(&self) -> io::Result<Vec<Dir>> {
        let ancestors = open_project_path(self.path())?;
        let registered = ancestors.last().ok_or(io::ErrorKind::InvalidInput)?;
        let registered = registered.try_clone()?.into_std_file();
        if file_identity(&registered)? != file_identity(self.directory())? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "project root changed",
            ));
        }
        Ok(ancestors)
    }
}

fn entry_identity(parent: &Dir, leaf: &str) -> io::Result<WindowsClaimIdentity> {
    let file = open_plain_file(parent, leaf)?;
    WindowsClaimIdentity::for_existing_entry(&parent.try_clone()?.into_std_file(), &file)
}

pub(crate) fn open_project_path(path: &Path) -> io::Result<Vec<Dir>> {
    let mut components = path.components();
    let (Some(Component::Prefix(prefix)), Some(Component::RootDir)) =
        (components.next(), components.next())
    else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let mut volume = PathBuf::from(prefix.as_os_str());
    volume.push(Path::new("\\"));
    let root = Dir::open_ambient_dir(volume, ambient_authority())?;
    let mut ancestors = vec![root];
    for component in components {
        let Component::Normal(name) = component else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let parent = ancestors.last().ok_or(io::ErrorKind::InvalidInput)?;
        let child = open_directory(parent, Path::new(name), false)?;
        ancestors.push(child);
    }
    Ok(ancestors)
}

fn open_parent(
    mut ancestors: Vec<Dir>,
    path: &ProjectRelativePath,
    create: bool,
) -> io::Result<(Vec<Dir>, &str)> {
    if path
        .as_str()
        .split('/')
        .any(|component| !create::valid_file_component(component))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut components = path.as_str().split('/').peekable();
    // The Windows directory handles omit FILE_SHARE_DELETE. Retain the full chain so
    // no ancestor can move while a relative open or publication is in progress.
    while let Some(component) = components.next() {
        if components.peek().is_none() {
            return Ok((ancestors, component));
        }
        let parent = ancestors.last().ok_or(io::ErrorKind::InvalidInput)?;
        let child = open_directory(parent, Path::new(component), create)?;
        ancestors.push(child);
    }
    Err(io::ErrorKind::InvalidInput.into())
}

pub(crate) fn open_relative_file(root: &File, path: &ProjectRelativePath) -> io::Result<File> {
    let root = Dir::from_std_file(root.try_clone()?);
    let (ancestors, name) = open_parent(vec![root], path, false)?;
    let parent = ancestors.last().ok_or(io::ErrorKind::InvalidInput)?;
    open_plain_file(parent, name)
}

fn open_plain_file(parent: &Dir, name: &str) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let file = parent.open_with(name, &options)?.into_std();
    if !reject_reparse(file.metadata()?)?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

pub(crate) fn open_directory(parent: &Dir, name: &Path, create: bool) -> io::Result<Dir> {
    let directory = match parent.open_dir_nofollow(name) {
        Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
            match parent.create_dir(name) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            parent.open_dir_nofollow(name)?
        }
        result => result?,
    };
    let file = directory.into_std_file();
    reject_reparse(file.metadata()?)?;
    Ok(Dir::from_std_file(file))
}

pub(crate) fn reject_reparse(metadata: Metadata) -> io::Result<Metadata> {
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "reparse point"));
    }
    Ok(metadata)
}

pub(crate) fn file_identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: file owns the handle and info is large enough for FileIdInfo's output.
    let read = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn keeps_a_project_root_pinned_while_accessing_its_files() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("project");
        fs::create_dir(&root).unwrap();
        let root = fs::canonicalize(root).unwrap();
        let bound = BoundProjectRoot::open(root.clone()).unwrap();
        bound.verify_current().unwrap();
        assert!(fs::rename(&root, scratch.path().join("moved")).is_err());

        let invalid = ProjectRelativePath::new("new folder/trailing dot.").unwrap();
        assert!(bound.create_file(&invalid, b"test fixture").is_err());
        assert!(!root.join("new folder").exists());

        let document = ProjectRelativePath::new("nested/résumé.txt").unwrap();
        bound.create_file(&document, b"test fixture").unwrap();
        assert_eq!(
            crate::project_file_read::read_project_text(&root, &document).unwrap(),
            "test fixture"
        );
    }

    #[test]
    fn retains_every_parent_until_relative_publication_finishes() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("project");
        fs::create_dir(&root).unwrap();
        let root = fs::canonicalize(root).unwrap();
        let path = ProjectRelativePath::new("outer/inner/file.txt").unwrap();
        let ancestors = open_project_path(&root).unwrap();
        let (ancestors, _) = open_parent(ancestors, &path, true).unwrap();
        assert!(fs::rename(root.join("outer"), scratch.path().join("moved")).is_err());
        drop(ancestors);
        fs::rename(root.join("outer"), scratch.path().join("moved")).unwrap();
    }
}
