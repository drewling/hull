//! Canonical directory-entry identities for Windows file claims.

use std::{
    fs::File,
    io,
    os::windows::{ffi::OsStringExt, io::AsRawHandle},
    path::PathBuf,
};
use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct WindowsClaimIdentity {
    pub(crate) volume_serial: u64,
    pub(crate) parent_file_id: [u8; 16],
    pub(crate) canonical_leaf: String,
}

impl WindowsClaimIdentity {
    /// Build a key for an already-open existing regular-file entry.
    ///
    /// `parent` and `leaf` must be handles opened relative to the registered project
    /// root with no-follow semantics. The caller retains the pinned ancestor chain until
    /// this returns. Failure to obtain an unambiguous normalized path is fail-closed.
    pub(crate) fn for_existing_entry(parent: &File, leaf: &File) -> io::Result<Self> {
        let (volume_serial, parent_file_id) = super::file_identity(parent)?;
        let parent_path = normalized_handle_path(parent)?;
        let leaf_path = normalized_handle_path(leaf)?;
        let leaf_parent = leaf_path.parent().ok_or(io::ErrorKind::InvalidData)?;
        let canonical_leaf = leaf_path
            .file_name()
            .ok_or(io::ErrorKind::InvalidData)?
            .to_str()
            .ok_or(io::ErrorKind::InvalidData)?
            .to_owned();

        // Both names come from handles, not caller text. Exact normalized parent
        // equality avoids accidentally keying an alias outside the pinned directory.
        if !parent_path.components().eq(leaf_parent.components()) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "normalized file parent differs from pinned parent",
            ));
        }

        Ok(Self {
            volume_serial,
            parent_file_id,
            canonical_leaf,
        })
    }
}

fn normalized_handle_path(file: &File) -> io::Result<PathBuf> {
    // FILE_NAME_NORMALIZED and VOLUME_NAME_DOS are both zero. Use a dynamic buffer
    // because long paths can exceed MAX_PATH. Windows returns the count including NUL.
    let mut capacity = 512u32;
    loop {
        let mut buffer = vec![0u16; capacity as usize];
        // SAFETY: the handle remains owned by `file`; buffer is writable for `capacity`
        // UTF-16 code units. Flags zero request normalized DOS-volume form.
        let written = unsafe {
            GetFinalPathNameByHandleW(file.as_raw_handle(), buffer.as_mut_ptr(), capacity, 0)
        };
        if written == 0 {
            return Err(io::Error::last_os_error());
        }
        if written < capacity {
            buffer.truncate(written as usize);
            return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer)));
        }
        capacity = written.checked_add(1).ok_or(io::ErrorKind::InvalidData)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::{
        fs,
        os::windows::fs::{MetadataExt, OpenOptionsExt},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_CASE_SENSITIVE_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FileCaseSensitiveInfo, SetFileInformationByHandle,
    };

    fn open_handle(path: &Path, directory: bool, reparse_point: bool) -> io::Result<File> {
        let mut options = fs::OpenOptions::new();
        options.read(true).share_mode(0x1 | 0x4); // READ | DELETE, deliberately no WRITE.
        let mut flags = if directory {
            FILE_FLAG_BACKUP_SEMANTICS
        } else {
            0
        };
        if reparse_point {
            flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        options.custom_flags(flags);
        options.open(path)
    }

    #[test]
    fn canonical_name_is_same_for_case_alias_in_default_directory() -> io::Result<()> {
        let scratch = tempfile::tempdir()?;
        let file = scratch.path().join("LongMixedName.txt");
        fs::write(&file, b"fixture")?;
        let parent = open_handle(scratch.path(), true, false)?;
        let first = open_handle(&file, false, false)?;
        let case_alias = open_handle(&scratch.path().join("longmixedname.TXT"), false, false)?;
        let a = WindowsClaimIdentity::for_existing_entry(&parent, &first)?;
        let b = WindowsClaimIdentity::for_existing_entry(&parent, &case_alias)?;
        assert_eq!(a, b);
        Ok(())
    }

    #[test]
    fn normalized_long_path_is_not_truncated_to_max_path() -> io::Result<()> {
        let scratch = tempfile::tempdir()?;
        let mut current = scratch.path().to_path_buf();
        for index in 0..8 {
            current.push(format!("segment-{index}-abcdefghijklmnop"));
            fs::create_dir(&current)?;
        }
        let file = current.join("fixture.txt");
        fs::write(&file, b"fixture")?;
        let parent = open_handle(&current, true, false)?;
        let leaf = open_handle(&file, false, false)?;
        let identity = WindowsClaimIdentity::for_existing_entry(&parent, &leaf)?;
        assert_eq!(identity.canonical_leaf, "fixture.txt");
        assert!(normalized_handle_path(&leaf)?.as_os_str().len() > 260);
        Ok(())
    }

    #[test]
    fn case_sensitive_directory_keeps_distinct_leaf_names_distinct() -> io::Result<()> {
        let scratch = tempfile::tempdir()?;
        let directory = scratch.path().join("case-sensitive");
        fs::create_dir(&directory)?;
        let mut options = fs::OpenOptions::new();
        options
            .read(true)
            .access_mode(0x80 | 0x100) // FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES
            .share_mode(0x1 | 0x2 | 0x4)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        let directory_handle = match options.open(&directory) {
            Ok(handle) => handle,
            Err(error) => {
                eprintln!("skipped: cannot open directory for case-sensitivity flag: {error}");
                return Ok(());
            }
        };
        let info = FILE_CASE_SENSITIVE_INFO { Flags: 1 };
        // SAFETY: handle refers to the directory and info has the documented struct size.
        let enabled = unsafe {
            SetFileInformationByHandle(
                directory_handle.as_raw_handle(),
                FileCaseSensitiveInfo,
                (&info as *const FILE_CASE_SENSITIVE_INFO).cast(),
                size_of::<FILE_CASE_SENSITIVE_INFO>() as u32,
            )
        };
        if enabled == 0 {
            let error = io::Error::last_os_error();
            eprintln!(
                "skipped: filesystem or policy does not allow case-sensitive directories: {error}"
            );
            return Ok(());
        }
        let upper = directory.join("A.txt");
        let lower = directory.join("a.txt");
        fs::write(&upper, b"upper")?;
        fs::write(&lower, b"lower")?;
        assert_ne!(fs::canonicalize(&upper)?, fs::canonicalize(&lower)?);
        let upper_handle = open_handle(&upper, false, false)?;
        let lower_handle = open_handle(&lower, false, false)?;
        assert_ne!(
            WindowsClaimIdentity::for_existing_entry(&directory_handle, &upper_handle)?,
            WindowsClaimIdentity::for_existing_entry(&directory_handle, &lower_handle)?
        );
        drop(upper_handle);
        drop(lower_handle);
        let root = super::super::BoundProjectRoot::open(fs::canonicalize(scratch.path())?)
            .map_err(io::Error::other)?;
        let lower_path = hull_core::ProjectRelativePath::new("case-sensitive/a.txt").unwrap();
        let identity = root.existing_file_claim_identity(&lower_path)?;
        assert!(root.replace_file(
            &lower_path,
            &identity,
            &hull_core::ContentHash::sha256(b"lower"),
            b"changed lower"
        )?);
        assert_eq!(fs::read(&upper)?, b"upper");
        assert_eq!(fs::read(&lower)?, b"changed lower");
        Ok(())
    }

    #[test]
    fn short_name_alias_converges_when_filesystem_exposes_one() -> io::Result<()> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

        let scratch = tempfile::tempdir()?;
        let file = scratch.path().join("LongFileNameForAliasCheck.txt");
        fs::write(&file, b"fixture")?;
        let wide: Vec<u16> = file.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut buffer = vec![0u16; 512];
        // SAFETY: nul-terminated input and writable output buffer.
        let length = unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), 512) };
        if length == 0 || length >= 512 {
            eprintln!("skipped: filesystem does not expose a short alias");
            return Ok(());
        }
        buffer.truncate(length as usize);
        let alias = PathBuf::from(std::ffi::OsString::from_wide(&buffer));
        let parent = open_handle(scratch.path(), true, false)?;
        let long_handle = open_handle(&file, false, false)?;
        let short_handle = open_handle(&alias, false, false)?;
        assert_eq!(
            WindowsClaimIdentity::for_existing_entry(&parent, &long_handle)?,
            WindowsClaimIdentity::for_existing_entry(&parent, &short_handle)?
        );
        Ok(())
    }

    #[test]
    fn same_leaf_name_under_different_parent_ids_is_distinct() -> io::Result<()> {
        let scratch = tempfile::tempdir()?;
        let one = scratch.path().join("one");
        let two = scratch.path().join("two");
        fs::create_dir(&one)?;
        fs::create_dir(&two)?;
        let first = one.join("file.txt");
        let second = two.join("file.txt");
        fs::write(&first, b"one")?;
        fs::write(&second, b"two")?;
        let identity = |parent_path: &Path, path: &Path| -> io::Result<_> {
            WindowsClaimIdentity::for_existing_entry(
                &open_handle(parent_path, true, false)?,
                &open_handle(path, false, false)?,
            )
        };
        assert_ne!(identity(&one, &first)?, identity(&two, &second)?);
        Ok(())
    }

    #[test]
    fn reparse_leaf_must_be_rejected_by_caller_before_identity() -> io::Result<()> {
        let scratch = tempfile::tempdir()?;
        let target = scratch.path().join("target.txt");
        let link = scratch.path().join("link.txt");
        fs::write(&target, b"fixture")?;
        if std::os::windows::fs::symlink_file(&target, &link).is_err() {
            eprintln!("skipped: symlink creation is unavailable");
            return Ok(());
        }
        let metadata = fs::symlink_metadata(&link)?;
        assert_ne!(metadata.file_attributes() & 0x400, 0);
        let nofollow = open_handle(&link, false, true)?;
        let metadata = nofollow.metadata()?;
        assert_ne!(metadata.file_attributes() & 0x400, 0);
        // Identity construction alone does not bless this handle. The integrating
        // resolver must call reject_reparse(metadata) before it reaches this helper.
        assert!(super::super::reject_reparse(metadata).is_err());
        Ok(())
    }
}
