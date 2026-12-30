//! Hash-guarded file replacement anchored to an already opened parent directory.
use hull_core::{ContentHash, SeatId};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
};

#[cfg(unix)]
use std::{
    ffi::CString,
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
};

#[cfg(windows)]
pub use windows::{
    create_directory_in_directory, create_file_in_directory, delete_empty_directory,
    open_directory_in_directory, open_file_in_directory, rename_new_directory_in_directory,
    replace_in_directory, validate_windows_leaf,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectFileWriteError {
    InvalidPath,
    Conflict,
    Io,
}

/// Replaces or deletes `leaf` in `parent` only if its content hash still equals `expected`
/// (`None` means the file must not exist). A successful replacement keeps the file's permissions.
#[cfg(unix)]
pub fn replace_in_directory<R: Read>(
    parent: &File,
    leaf: &CString,
    expected: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let current = current_hash(parent, leaf)?;
    if current.as_ref().map(|(hash, _)| hash) != expected {
        return Err(ProjectFileWriteError::Conflict);
    }
    let Some(after) = after else {
        if let Some(expected) = expected {
            delete_file_at(parent, leaf, expected)?;
        }
        return Ok(None);
    };
    let permissions = current.map(|(_, permissions)| permissions);
    write_replacement(parent, leaf, expected, permissions, after)
}

#[cfg(unix)]
fn delete_file_at(
    parent: &File,
    leaf: &CString,
    expected: &ContentHash,
) -> Result<(), ProjectFileWriteError> {
    if current_hash(parent, leaf)?.as_ref().map(|(hash, _)| hash) != Some(expected) {
        return Err(ProjectFileWriteError::Conflict);
    }
    // SAFETY: parent is an open directory and leaf is NUL-terminated.
    if unsafe { libc::unlinkat(parent.as_raw_fd(), leaf.as_ptr(), 0) } != 0 {
        return Err(ProjectFileWriteError::Io);
    }
    Ok(())
}

#[cfg(unix)]
fn write_replacement<R: Read>(
    parent: &File,
    leaf: &CString,
    expected: Option<&ContentHash>,
    permissions: Option<fs::Permissions>,
    mut after: R,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let (temporary_name, mut temporary) = create_temporary_file(parent)?;
    let result = (|| {
        io::copy(&mut after, &mut temporary).map_err(|_| ProjectFileWriteError::Io)?;
        temporary.flush().map_err(|_| ProjectFileWriteError::Io)?;
        if let Some(permissions) = permissions {
            temporary
                .set_permissions(permissions)
                .map_err(|_| ProjectFileWriteError::Io)?;
        }
        let (after_hash, _) = hash_open_file(&mut temporary)?;
        if current_hash(parent, leaf)?.as_ref().map(|(hash, _)| hash) != expected {
            return Err(ProjectFileWriteError::Conflict);
        }
        install_temporary_file(parent, &temporary_name, &temporary, leaf, expected)?;
        Ok(Some(after_hash))
    })();
    if result.is_err() {
        remove_temporary_file(parent, &temporary_name, &temporary);
    }
    result
}

#[cfg(unix)]
fn create_temporary_file(parent: &File) -> Result<(CString, File), ProjectFileWriteError> {
    let name = CString::new(format!(".hull-{}.tmp", SeatId::new()))
        .map_err(|_| ProjectFileWriteError::Io)?;
    // SAFETY: parent is an open directory and name is NUL-terminated. O_EXCL avoids collisions.
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o666,
        )
    };
    if descriptor < 0 {
        return Err(ProjectFileWriteError::Io);
    }
    // SAFETY: openat returned a fresh descriptor and File assumes its ownership.
    let file = unsafe { File::from_raw_fd(descriptor) };
    Ok((name, file))
}

#[cfg(unix)]
fn install_temporary_file(
    parent: &File,
    temporary: &CString,
    temporary_file: &File,
    leaf: &CString,
    expected: Option<&ContentHash>,
) -> Result<(), ProjectFileWriteError> {
    // macOS rename/link/unlink are name-based; checks catch prior swaps, not same-user races.
    verify_named_file_matches(parent, temporary, temporary_file)?;
    let result = if expected.is_some() {
        // SAFETY: both names are NUL-terminated and relative to the same open directory.
        unsafe {
            libc::renameat(
                parent.as_raw_fd(),
                temporary.as_ptr(),
                parent.as_raw_fd(),
                leaf.as_ptr(),
            )
        }
    } else {
        // SAFETY: both names are NUL-terminated and relative to the same open directory.
        unsafe {
            libc::linkat(
                parent.as_raw_fd(),
                temporary.as_ptr(),
                parent.as_raw_fd(),
                leaf.as_ptr(),
                0,
            )
        }
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        return if expected.is_none() && error.kind() == io::ErrorKind::AlreadyExists {
            Err(ProjectFileWriteError::Conflict)
        } else {
            Err(ProjectFileWriteError::Io)
        };
    }
    if expected.is_none() {
        remove_temporary_file(parent, temporary, temporary_file);
    }
    Ok(())
}

#[cfg(unix)]
fn remove_temporary_file(parent: &File, temporary: &CString, temporary_file: &File) {
    if verify_named_file_matches(parent, temporary, temporary_file).is_err() {
        tracing::warn!("temporary project write entry changed; leaving it untouched");
        return;
    }
    // SAFETY: parent is an open directory and temporary is NUL-terminated.
    if unsafe { libc::unlinkat(parent.as_raw_fd(), temporary.as_ptr(), 0) } != 0 {
        tracing::warn!("could not remove temporary project write");
    }
}

#[cfg(unix)]
fn open_named_file(parent: &File, name: &CString) -> Result<Option<File>, ProjectFileWriteError> {
    // SAFETY: parent is an open directory and name is NUL-terminated.
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else if error.raw_os_error() == Some(libc::ELOOP) {
            Err(ProjectFileWriteError::Conflict)
        } else {
            Err(ProjectFileWriteError::Io)
        };
    }
    // SAFETY: openat returned a fresh descriptor and File assumes its ownership.
    Ok(Some(unsafe { File::from_raw_fd(descriptor) }))
}

#[cfg(unix)]
fn verify_named_file_matches(
    parent: &File,
    name: &CString,
    expected_file: &File,
) -> Result<(), ProjectFileWriteError> {
    // SAFETY: libc::stat is a plain C struct with no invalid bit patterns.
    let mut named_metadata: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: parent is an open directory and name is NUL-terminated; fstatat fills the struct.
    let result = unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            &mut named_metadata,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Err(ProjectFileWriteError::Conflict)
        } else {
            Err(ProjectFileWriteError::Io)
        };
    }
    let expected_metadata = expected_file
        .metadata()
        .map_err(|_| ProjectFileWriteError::Io)?;
    if named_metadata.st_dev as u64 != expected_metadata.dev()
        || named_metadata.st_ino as u64 != expected_metadata.ino()
    {
        return Err(ProjectFileWriteError::Conflict);
    }
    Ok(())
}

fn hash_open_file(
    file: &mut File,
) -> Result<(ContentHash, fs::Permissions), ProjectFileWriteError> {
    let metadata = file.metadata().map_err(|_| ProjectFileWriteError::Io)?;
    if !metadata.is_file() {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| ProjectFileWriteError::Io)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| ProjectFileWriteError::Io)?;
        if count == 0 {
            break;
        }
        digest.update(buffer.get(..count).ok_or(ProjectFileWriteError::Io)?);
    }
    let hash = ContentHash::from_sha256_digest(digest.finalize().into());
    Ok((hash, metadata.permissions()))
}

#[cfg(unix)]
fn current_hash(
    parent: &File,
    name: &CString,
) -> Result<Option<(ContentHash, fs::Permissions)>, ProjectFileWriteError> {
    let Some(mut file) = open_named_file(parent, name)? else {
        return Ok(None);
    };
    hash_open_file(&mut file).map(Some)
}

#[cfg(windows)]
mod windows {
    use super::{ContentHash, ProjectFileWriteError, SeatId, hash_open_file};
    use std::{
        ffi::{CStr, CString},
        fs::File,
        io::{self, Read, Write},
        mem::{offset_of, size_of, size_of_val},
        os::windows::{
            fs::MetadataExt,
            io::{AsRawHandle, FromRawHandle},
        },
        ptr::{self, null, null_mut},
    };
    use windows_sys::{
        Wdk::{
            Foundation::OBJECT_ATTRIBUTES,
            Storage::FileSystem::{
                FILE_CREATE, FILE_DIRECTORY_FILE, FILE_DISPOSITION_DELETE,
                FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_INFORMATION_EX,
                FILE_DISPOSITION_POSIX_SEMANTICS, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
                FILE_OPEN_REPARSE_POINT, FILE_RENAME_IGNORE_READONLY_ATTRIBUTE,
                FILE_RENAME_INFORMATION, FILE_RENAME_INFORMATION_0, FILE_RENAME_POSIX_SEMANTICS,
                FILE_RENAME_REPLACE_IF_EXISTS, FILE_SYNCHRONOUS_IO_NONALERT,
                FileDispositionInformationEx, FileRenameInformationEx, NtCreateFile,
                NtQuerySecurityObject, NtSetInformationFile,
            },
        },
        Win32::{
            Foundation::{
                NTSTATUS, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, STATUS_BUFFER_TOO_SMALL,
                STATUS_DELETE_PENDING, STATUS_FILE_IS_A_DIRECTORY, STATUS_OBJECT_NAME_COLLISION,
                STATUS_OBJECT_NAME_NOT_FOUND, STATUS_SHARING_VIOLATION, UNICODE_STRING,
            },
            Security::DACL_SECURITY_INFORMATION,
            Storage::FileSystem::{
                DELETE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_GENERIC_READ,
                FILE_GENERIC_WRITE, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
                FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo, GetFileInformationByHandleEx,
                SYNCHRONIZE,
            },
            System::IO::IO_STATUS_BLOCK,
        },
    };

    /// Hash-guarded replacement within the open directory. Windows leaf names are UTF-8.
    pub fn replace_in_directory<R: Read>(
        parent: &File,
        leaf: &CString,
        expected: Option<&ContentHash>,
        after: Option<R>,
    ) -> Result<Option<ContentHash>, ProjectFileWriteError> {
        let leaf = windows_leaf(leaf)?;
        // Replacement needs delete sharing for the native rename. Deletion uses the same handle
        // throughout and can deny delete sharing to keep other handles from renaming the entry.
        let (access, share) = if after.is_none() {
            (FILE_GENERIC_READ | DELETE, FILE_SHARE_READ)
        } else {
            (FILE_GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE)
        };
        let mut current = open_named_file(parent, &leaf, access, share)?;
        let before = current.as_mut().map(hash_open_file).transpose()?;
        if before.as_ref().map(|(hash, _)| hash) != expected {
            return Err(ProjectFileWriteError::Conflict);
        }
        let Some(mut after) = after else {
            if let Some(current) = current {
                verify_named_file_matches(parent, &leaf, &current)?;
                delete_by_handle(&current)?;
            }
            return Ok(None);
        };

        let descriptor = current.as_ref().map(access_descriptor).transpose()?;
        let temporary_name: Vec<u16> = format!(".hull-{}.tmp", SeatId::new())
            .encode_utf16()
            .collect();
        let mut temporary = open_relative(
            parent,
            &temporary_name,
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
            0,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
            descriptor.as_deref(),
        )
        .map_err(status_error)?;
        let result = (|| {
            io::copy(&mut after, &mut temporary).map_err(|_| ProjectFileWriteError::Io)?;
            temporary.flush().map_err(|_| ProjectFileWriteError::Io)?;
            if let Some((_, permissions)) = before {
                temporary
                    .set_permissions(permissions)
                    .map_err(|_| ProjectFileWriteError::Io)?;
            }
            let (after_hash, _) = hash_open_file(&mut temporary)?;
            if let Some(current) = current.as_mut() {
                if Some(&hash_open_file(current)?.0) != expected {
                    return Err(ProjectFileWriteError::Conflict);
                }
                // Reopening the name detects rebinding while the replacement was prepared.
                verify_named_file_matches(parent, &leaf, current)?;
            }
            rename_by_handle(Some(parent), &leaf, &temporary, current.is_some())?;
            Ok(Some(after_hash))
        })();
        if result.is_err() && delete_by_handle(&temporary).is_err() {
            tracing::warn!("could not remove temporary project write");
        }
        result
    }

    /// Opens a regular file without following reparse points or reopening its parent by path.
    pub fn open_file_in_directory(parent: &File, name: &CStr) -> io::Result<File> {
        open_child(parent, name, FILE_OPEN, FILE_NON_DIRECTORY_FILE)
    }

    /// Opens or creates a directory relative to its already opened parent.
    pub fn open_directory_in_directory(
        parent: &File,
        name: &CStr,
        create: bool,
    ) -> io::Result<File> {
        let disposition = if create { FILE_OPEN_IF } else { FILE_OPEN };
        open_child(parent, name, disposition, FILE_DIRECTORY_FILE)
    }

    /// Checks that a Git or project path component can be used as a Windows leaf name.
    pub fn validate_windows_leaf(name: &CStr) -> io::Result<()> {
        windows_leaf(name)
            .map(|_| ())
            .map_err(|_| io::ErrorKind::InvalidInput.into())
    }

    /// Creates a directory exclusively, holding delete access for publication by handle.
    pub fn create_directory_in_directory(parent: &File, name: &CStr) -> io::Result<File> {
        let name = windows_leaf(name).map_err(|_| io::ErrorKind::InvalidInput)?;
        open_relative(
            parent,
            &name,
            FILE_GENERIC_READ | DELETE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_CREATE,
            FILE_DIRECTORY_FILE,
            None,
        )
        .map_err(status_io_error)
    }

    /// Creates a regular file exclusively within its already opened parent.
    pub fn create_file_in_directory(parent: &File, name: &CStr) -> io::Result<File> {
        let name = windows_leaf(name).map_err(|_| io::ErrorKind::InvalidInput)?;
        open_relative(
            parent,
            &name,
            FILE_GENERIC_WRITE,
            0,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
            None,
        )
        .map_err(status_io_error)
    }

    /// Publishes a staged directory under a new name within its current parent.
    pub fn rename_new_directory_in_directory(
        name: &CStr,
        directory: &File,
    ) -> Result<(), ProjectFileWriteError> {
        rename_by_handle(None, &windows_leaf(name)?, directory, false)
    }

    /// Removes an empty staged directory through the handle that created it.
    pub fn delete_empty_directory(directory: &File) -> Result<(), ProjectFileWriteError> {
        delete_by_handle(directory)
    }

    fn windows_leaf(leaf: &CStr) -> Result<Vec<u16>, ProjectFileWriteError> {
        let name = leaf
            .to_str()
            .map_err(|_| ProjectFileWriteError::InvalidPath)?;
        // NT relative names are not normalized by Win32. Reject path and stream syntax explicitly.
        if name.is_empty()
            || name.ends_with(['.', ' '])
            || name.chars().any(|c| c < ' ' || "<>:\"/\\|?*".contains(c))
        {
            return Err(ProjectFileWriteError::InvalidPath);
        }
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end_matches(' ');
        let upper = stem.to_ascii_uppercase();
        let numbered_device = upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|suffix| suffix.chars().count() == 1 && "123456789¹²³".contains(suffix));
        if numbered_device
            || matches!(
                upper.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
        {
            return Err(ProjectFileWriteError::InvalidPath);
        }
        let name: Vec<u16> = name.encode_utf16().collect();
        if name.len() > 255 {
            return Err(ProjectFileWriteError::InvalidPath);
        }
        Ok(name)
    }

    fn open_child(
        parent: &File,
        name: &CStr,
        disposition: u32,
        file_type: u32,
    ) -> io::Result<File> {
        let name = windows_leaf(name).map_err(|_| io::ErrorKind::InvalidInput)?;
        let result = open_relative(
            parent,
            &name,
            FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            disposition,
            file_type,
            None,
        );
        let file = result.map_err(status_io_error)?;
        if is_reparse_point(&file)? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(file)
    }

    fn open_named_file(
        parent: &File,
        name: &[u16],
        access: u32,
        share: u32,
    ) -> Result<Option<File>, ProjectFileWriteError> {
        let opened = open_relative(
            parent,
            name,
            access,
            share,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
            None,
        );
        match opened {
            Err(STATUS_OBJECT_NAME_NOT_FOUND) => Ok(None),
            Err(status) => Err(status_error(status)),
            Ok(file) if is_reparse_point(&file).map_err(|_| ProjectFileWriteError::Io)? => {
                Err(ProjectFileWriteError::Conflict)
            }
            Ok(file) => Ok(Some(file)),
        }
    }

    fn is_reparse_point(file: &File) -> io::Result<bool> {
        Ok(file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }

    fn status_io_error(status: NTSTATUS) -> io::Error {
        // SAFETY: this function maps a native status code to its Win32 error equivalent.
        io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)
    }

    fn open_relative(
        parent: &File,
        name: &[u16],
        access: u32,
        share: u32,
        disposition: u32,
        file_type: u32,
        descriptor: Option<&[usize]>,
    ) -> Result<File, NTSTATUS> {
        let length = size_of_val(name) as u16;
        let name = UNICODE_STRING {
            Length: length,
            MaximumLength: length,
            Buffer: name.as_ptr().cast_mut(),
        };
        let attributes = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: parent.as_raw_handle(),
            ObjectName: &name,
            Attributes: OBJ_CASE_INSENSITIVE,
            SecurityDescriptor: descriptor.map_or(null(), |buffer| buffer.as_ptr().cast()),
            SecurityQualityOfService: null(),
        };
        let mut handle = null_mut();
        // SAFETY: input structures and buffer stay alive through the synchronous call.
        let status = unsafe {
            NtCreateFile(
                &mut handle,
                access | SYNCHRONIZE,
                &attributes,
                &mut IO_STATUS_BLOCK::default(),
                null(),
                FILE_ATTRIBUTE_NORMAL,
                share,
                disposition,
                FILE_SYNCHRONOUS_IO_NONALERT | file_type | FILE_OPEN_REPARSE_POINT,
                null(),
                0,
            )
        };
        if status < 0 {
            return Err(status);
        }
        // SAFETY: NtCreateFile returned a new owned handle.
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    // Supply the source DACL at creation so the replacement can inherit its access restrictions.
    fn access_descriptor(file: &File) -> Result<Vec<usize>, ProjectFileWriteError> {
        let mut length = 0;
        // SAFETY: a null descriptor with zero capacity asks for the required byte count.
        let status = unsafe {
            NtQuerySecurityObject(
                file.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                null_mut(),
                0,
                &mut length,
            )
        };
        if status != STATUS_BUFFER_TOO_SMALL || (length as usize) < size_of::<u32>() {
            return Err(ProjectFileWriteError::Io);
        }
        let mut descriptor = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        // SAFETY: descriptor has at least length writable, aligned bytes.
        let status = unsafe {
            NtQuerySecurityObject(
                file.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                descriptor.as_mut_ptr().cast(),
                length,
                &mut length,
            )
        };
        check_status(status)?;
        Ok(descriptor)
    }

    fn verify_named_file_matches(
        parent: &File,
        name: &[u16],
        current: &File,
    ) -> Result<(), ProjectFileWriteError> {
        let named = open_named_file(
            parent,
            name,
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_DELETE,
        )?
        .ok_or(ProjectFileWriteError::Conflict)?;
        if file_identity(&named)? != file_identity(current)? {
            return Err(ProjectFileWriteError::Conflict);
        }
        Ok(())
    }

    fn file_identity(file: &File) -> Result<(u64, [u8; 16]), ProjectFileWriteError> {
        let mut info = FILE_ID_INFO::default();
        // SAFETY: the buffer matches the layout and size of the FileIdInfo query.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
            )
        };
        if ok == 0 {
            return Err(ProjectFileWriteError::Io);
        }
        Ok((info.VolumeSerialNumber, info.FileId.Identifier))
    }

    fn rename_by_handle(
        parent: Option<&File>,
        name: &[u16],
        temporary: &File,
        replace_existing: bool,
    ) -> Result<(), ProjectFileWriteError> {
        let name_size = size_of_val(name);
        let buffer_size = size_of::<FILE_RENAME_INFORMATION>() + name_size;
        let mut buffer = vec![0usize; buffer_size.div_ceil(size_of::<usize>())];
        let information = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
        let flags = if replace_existing {
            FILE_RENAME_REPLACE_IF_EXISTS
                | FILE_RENAME_POSIX_SEMANTICS
                | FILE_RENAME_IGNORE_READONLY_ATTRIBUTE
        } else {
            0
        };
        // SAFETY: buffer has room and alignment for the header followed by the UTF-16 name.
        let status = unsafe {
            information.write(FILE_RENAME_INFORMATION {
                Anonymous: FILE_RENAME_INFORMATION_0 { Flags: flags },
                RootDirectory: parent.map_or(null_mut(), AsRawHandle::as_raw_handle),
                FileNameLength: name_size as u32,
                FileName: [0],
            });
            ptr::copy_nonoverlapping(
                name.as_ptr(),
                buffer
                    .as_mut_ptr()
                    .cast::<u8>()
                    .add(offset_of!(FILE_RENAME_INFORMATION, FileName))
                    .cast(),
                name.len(),
            );
            NtSetInformationFile(
                temporary.as_raw_handle(),
                &mut IO_STATUS_BLOCK::default(),
                information.cast(),
                buffer_size as u32,
                FileRenameInformationEx,
            )
        };
        check_status(status)
    }

    fn delete_by_handle(file: &File) -> Result<(), ProjectFileWriteError> {
        let information = FILE_DISPOSITION_INFORMATION_EX {
            Flags: FILE_DISPOSITION_DELETE
                | FILE_DISPOSITION_POSIX_SEMANTICS
                | FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE,
        };
        // SAFETY: the information buffer matches the FileDispositionInformationEx class.
        let status = unsafe {
            NtSetInformationFile(
                file.as_raw_handle(),
                &mut IO_STATUS_BLOCK::default(),
                (&raw const information).cast(),
                size_of_val(&information) as u32,
                FileDispositionInformationEx,
            )
        };
        check_status(status)
    }

    fn check_status(status: NTSTATUS) -> Result<(), ProjectFileWriteError> {
        if status < 0 {
            Err(status_error(status))
        } else {
            Ok(())
        }
    }

    fn status_error(status: NTSTATUS) -> ProjectFileWriteError {
        match status {
            STATUS_OBJECT_NAME_COLLISION | STATUS_SHARING_VIOLATION | STATUS_DELETE_PENDING => {
                ProjectFileWriteError::Conflict
            }
            STATUS_FILE_IS_A_DIRECTORY => ProjectFileWriteError::InvalidPath,
            _ => ProjectFileWriteError::Io,
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::{ProjectFileWriteError, replace_in_directory};
    use super::{open_directory_in_directory, open_file_in_directory};
    use std::{
        ffi::CString,
        fs::{self, File, OpenOptions},
        io::{self, Read},
        os::windows::fs::OpenOptionsExt,
        path::Path,
    };

    fn open_parent(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
    }

    struct OnRead<F>(Option<F>);

    impl<F: FnOnce() -> io::Result<()>> Read for OnRead<F> {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            if let Some(action) = self.0.take() {
                action()?;
            }
            Ok(0)
        }
    }

    #[test]
    fn windows_replacement_preserves_readonly_permission_and_guards_delete() {
        let directory = tempfile::tempdir().unwrap();
        let parent = open_parent(directory.path()).unwrap();
        let leaf = CString::new("café.txt").unwrap();
        let file = directory.path().join("café.txt");
        let initial = replace_in_directory(&parent, &leaf, None, Some(&b"initial"[..]))
            .unwrap()
            .unwrap();
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions).unwrap();

        let updated = replace_in_directory(&parent, &leaf, Some(&initial), Some(&b"updated"[..]))
            .unwrap()
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"updated");
        assert!(fs::metadata(&file).unwrap().permissions().readonly());
        assert_eq!(
            replace_in_directory::<&[u8]>(&parent, &leaf, Some(&initial), None),
            Err(ProjectFileWriteError::Conflict),
        );
        assert_eq!(
            replace_in_directory::<&[u8]>(&parent, &leaf, Some(&updated), None),
            Ok(None),
        );
        assert!(!file.exists());
    }

    #[test]
    fn windows_creation_refuses_a_concurrently_created_leaf_without_leaving_a_temporary_file() {
        let directory = tempfile::tempdir().unwrap();
        let parent = open_parent(directory.path()).unwrap();
        let leaf = CString::new("entry").unwrap();
        let file = directory.path().join("entry");
        let race = OnRead(Some(|| fs::write(&file, "another writer")));
        assert_eq!(
            replace_in_directory(&parent, &leaf, None, Some(race)),
            Err(ProjectFileWriteError::Conflict),
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "another writer");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn windows_replacement_refuses_a_rebound_name_with_the_same_hash() {
        let directory = tempfile::tempdir().unwrap();
        let parent = open_parent(directory.path()).unwrap();
        let leaf = CString::new("entry").unwrap();
        let file = directory.path().join("entry");
        let original = directory.path().join("original");
        let before = replace_in_directory(&parent, &leaf, None, Some(&b"original"[..]))
            .unwrap()
            .unwrap();
        let race = OnRead(Some(|| {
            fs::rename(&file, &original)?;
            fs::write(&file, "original")
        }));
        assert_eq!(
            replace_in_directory(&parent, &leaf, Some(&before), Some(race)),
            Err(ProjectFileWriteError::Conflict),
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "original");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    }

    #[test]
    fn windows_open_directory_is_used_after_it_is_renamed() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("original");
        fs::create_dir(&original).unwrap();
        let parent = open_parent(&original).unwrap();
        let moved = directory.path().join("moved");
        fs::rename(&original, &moved).unwrap();
        fs::create_dir(&original).unwrap();
        let child = open_directory_in_directory(&parent, c"child", true).unwrap();
        let leaf = CString::new("entry").unwrap();
        replace_in_directory(&child, &leaf, None, Some(&b"inside held directory"[..])).unwrap();
        let mut file = open_file_in_directory(&child, &leaf).unwrap();
        let mut contents = String::new();
        file.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, "inside held directory");
        assert!(moved.join("child/entry").is_file());
        assert!(!original.join("child").exists());
    }
}
