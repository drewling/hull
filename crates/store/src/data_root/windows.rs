//! Owner-only directory and file creation for Windows update transactions.

use cap_std::fs::Dir;
use std::{
    ffi::c_void,
    fs::File,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf},
    ptr,
};

use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
        WIN32_ERROR,
    },
    Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
    },
    Security::{
        ACCESS_ALLOWED_ACE, DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorControl,
        GetSecurityDescriptorDacl, GetTokenInformation, OWNER_SECURITY_INFORMATION,
        SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_ADD_FILE, FILE_ALL_ACCESS, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileAttributeTagInfo,
        GetFileInformationByHandleEx,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

mod migration;
pub use migration::{ProfileAclMigration, migrate_legacy_profile_acl};

const OBJ_CASE_INSENSITIVE: u32 = 0x40;
const FILE_OPEN: u32 = 1;
const FILE_CREATE: u32 = 2;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
const FILE_TRAVERSE_ACCESS: u32 = 0x0000_0020;
const FILE_READ_ATTRIBUTES_ACCESS: u32 = 0x0000_0080;
const FILE_ADD_SUBDIRECTORY_ACCESS: u32 = 0x0000_0004;

const DELETE_ACCESS: u32 = 0x0001_0000;
const READ_CONTROL_ACCESS: u32 = 0x0002_0000;
const SYNCHRONIZE_ACCESS: u32 = 0x0010_0000;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: HANDLE,
    object_name: *mut UnicodeString,
    attributes: u32,
    security_descriptor: *mut c_void,
    security_quality_of_service: *mut c_void,
}

#[repr(C)]
union IoStatusValue {
    status: i32,
    pointer: *mut c_void,
}

#[repr(C)]
struct IoStatusBlock {
    status: IoStatusValue,
    information: usize,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtCreateFile(
        file_handle: *mut HANDLE,
        desired_access: u32,
        object_attributes: *const ObjectAttributes,
        io_status_block: *mut IoStatusBlock,
        allocation_size: *const i64,
        file_attributes: u32,
        share_access: u32,
        create_disposition: u32,
        create_options: u32,
        ea_buffer: *const c_void,
        ea_length: u32,
    ) -> i32;
    fn RtlNtStatusToDosError(status: i32) -> WIN32_ERROR;
}

/// Holds the opened data-root directory and every ancestor handle for the Runtime lifetime.
pub(crate) struct PinnedDataRoot {
    directory: File,
    _ancestor_handles: Vec<File>,
}

impl PinnedDataRoot {
    pub(crate) fn verify_private(&self) -> io::Result<()> {
        verify_private_directory(&self.directory, &current_user_sid()?)
    }

    pub(crate) fn verify_private_tree(&self) -> io::Result<()> {
        let user_sid = current_user_sid()?;
        verify_private_directory(&self.directory, &user_sid)?;
        let mut directories = vec![self.directory.try_clone()?];
        while let Some(directory) = directories.pop() {
            let entries = Dir::from_std_file(directory.try_clone()?);
            for entry in entries.entries()? {
                let entry = entry?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| invalid_data("profile entry name is not valid Unicode"))?;
                // The type hint chooses the handle type. The opened handle is checked again.
                if entry.file_type()?.is_dir() {
                    let child = open_relative_directory(&directory, &name, false)?;
                    verify_private_descendant(&child, &user_sid, true).map_err(|error| {
                        io::Error::new(error.kind(), format!("profile directory {name}: {error}"))
                    })?;
                    directories.push(child);
                } else {
                    let child = open_relative(&directory, &name, FILE_OPEN, None)?;
                    verify_private_descendant(&child, &user_sid, false).map_err(|error| {
                        io::Error::new(error.kind(), format!("profile file {name}: {error}"))
                    })?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn try_clone_directory(&self) -> io::Result<File> {
        self.directory.try_clone()
    }
}

/// Pins the original directory chain and creates missing directories with owner-only DACLs.
pub(crate) fn prepare_data_root(path: &Path) -> io::Result<PinnedDataRoot> {
    let mut path = std::path::absolute(path)
        .map_err(|error| context(error, "resolve absolute data-root path"))?;
    let mut missing = Vec::new();
    let (parent, leaf, mut ancestors) = loop {
        match pin_parent(&path) {
            Ok(opened) => break opened,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(|| invalid_data("data root has no valid directory name"))?;
                validate_leaf_name(name)?;
                missing.push(name.to_owned());
                if !path.pop() {
                    return Err(context(error, "open data-root parent by handle"));
                }
            }
            Err(error) => return Err(context(error, "open data-root parent by handle")),
        }
    };
    let mut directory = open_or_create_data_directory(&parent, &leaf)?;
    ancestors.push(parent);
    for leaf in missing.iter().rev() {
        let child = open_or_create_data_directory(&directory, leaf)?;
        ancestors.push(directory);
        directory = child;
    }
    Ok(PinnedDataRoot {
        directory,
        _ancestor_handles: ancestors,
    })
}

fn open_or_create_data_directory(parent: &File, leaf: &str) -> io::Result<File> {
    let directory = match open_relative_directory(parent, leaf, false) {
        Ok(directory) => directory,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let user_sid = current_user_sid()?;
            open_or_create_private_directory(parent, leaf, &user_sid)
                .map_err(|error| context(error, "create owner-only data root"))?
        }
        Err(error) => return Err(context(error, "open existing data-root directory")),
    };
    verify_directory_type(&directory)?;
    Ok(directory)
}

fn pin_parent(path: &Path) -> io::Result<(File, String, Vec<File>)> {
    let components: Vec<_> = path.components().collect();
    let mut prefix = None;
    let mut normal = Vec::new();
    for component in components {
        match component {
            Component::Prefix(value) => prefix = Some(value),
            Component::RootDir => {}
            Component::Normal(name) => normal.push(name.to_owned()),
            Component::CurDir | Component::ParentDir => {
                return Err(invalid_data(
                    "absolute directory path contains a relative component",
                ));
            }
        }
    }
    let Some(prefix) = prefix else {
        return Err(invalid_data("directory path is not a drive path"));
    };
    if !matches!(
        prefix.kind(),
        std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
    ) || normal.is_empty()
    {
        return Err(invalid_data("directory path must be on a local drive"));
    }
    let leaf = normal
        .pop()
        .and_then(|name| name.into_string().ok())
        .ok_or_else(|| invalid_data("directory name is not valid Unicode"))?;
    validate_leaf_name(&leaf)?;
    let parent_count = normal.len();
    let mut path = PathBuf::from(prefix.as_os_str());
    path.push("\\");
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: the volume root is opened without following a final reparse point.
    let root = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_TRAVERSE_ACCESS
                | FILE_READ_ATTRIBUTES_ACCESS
                | SYNCHRONIZE_ACCESS
                | if parent_count == 0 {
                    READ_CONTROL_ACCESS | FILE_ADD_SUBDIRECTORY_ACCESS
                } else {
                    0
                },
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            windows_sys::Win32::Storage::FileSystem::OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if root == INVALID_HANDLE_VALUE {
        return Err(context(io::Error::last_os_error(), "open drive root"));
    }
    // SAFETY: CreateFileW returned an owned directory handle.
    let root = unsafe { File::from_raw_handle(root.cast()) };
    verify_directory_type(&root)?;
    let mut pinned = vec![root];
    for (index, component) in normal.into_iter().enumerate() {
        path.push(component);
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: each absolute path prefix is opened without following its final reparse point.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_TRAVERSE_ACCESS
                    | FILE_READ_ATTRIBUTES_ACCESS
                    | SYNCHRONIZE_ACCESS
                    | if index + 1 == parent_count {
                        READ_CONTROL_ACCESS | FILE_ADD_SUBDIRECTORY_ACCESS
                    } else {
                        0
                    },
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                windows_sys::Win32::Storage::FileSystem::OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(context(
                io::Error::last_os_error(),
                "open absolute parent path prefix",
            ));
        }
        // SAFETY: CreateFileW returned an owned directory handle.
        let directory = unsafe { File::from_raw_handle(handle.cast()) };
        verify_directory_type(&directory)?;
        pinned.push(directory);
    }
    let directory = pinned
        .pop()
        .ok_or_else(|| invalid_data("directory parent is absent"))?;
    Ok((directory, leaf, pinned))
}

#[cfg(test)]
mod drive_root_tests {
    use super::*;

    #[test]
    fn direct_child_of_drive_root_has_a_parent() {
        let temporary = std::env::temp_dir();
        let prefix = temporary
            .components()
            .find_map(|component| match component {
                Component::Prefix(prefix) => Some(prefix),
                _ => None,
            });
        let prefix = prefix.expect("Windows temp directory is on a drive");
        let path = PathBuf::from(prefix.as_os_str())
            .join("\\")
            .join("HullData");
        match pin_parent(&path) {
            Ok((_, leaf, ancestors)) => {
                assert_eq!(leaf, "HullData");
                assert!(ancestors.is_empty());
            }
            Err(error) => assert_ne!(error.kind(), io::ErrorKind::InvalidData, "{error}"),
        }
    }
}

fn open_relative_directory(parent: &File, name: &str, writable: bool) -> io::Result<File> {
    let extra_access = if writable {
        FILE_ADD_SUBDIRECTORY_ACCESS | FILE_LIST_DIRECTORY
    } else {
        FILE_LIST_DIRECTORY
    };
    open_relative_directory_with(parent, name, FILE_OPEN, None, extra_access)
}

fn open_relative_directory_with(
    parent: &File,
    name: &str,
    disposition: u32,
    security_descriptor: Option<&LocalSecurityDescriptor>,
    extra_access: u32,
) -> io::Result<File> {
    validate_leaf_name(name)?;
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    let byte_length = u16::try_from(wide.len() * 2).map_err(|_| invalid_data("name too long"))?;
    let mut object_name = UnicodeString {
        length: byte_length,
        maximum_length: byte_length,
        buffer: wide.as_mut_ptr(),
    };
    let attributes = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: parent.as_raw_handle().cast(),
        object_name: &mut object_name,
        attributes: OBJ_CASE_INSENSITIVE,
        security_descriptor: security_descriptor.map_or(ptr::null_mut(), |value| value.0),
        security_quality_of_service: ptr::null_mut(),
    };
    let mut handle = ptr::null_mut();
    let mut status_block = IoStatusBlock {
        status: IoStatusValue { status: 0 },
        information: 0,
    };
    let access = FILE_TRAVERSE_ACCESS
        | FILE_READ_ATTRIBUTES_ACCESS
        | SYNCHRONIZE_ACCESS
        | READ_CONTROL_ACCESS
        | extra_access;
    // SAFETY: name/attributes remain live; parent is a pinned directory handle. The directory
    // create/open is relative and explicitly opens reparse points for rejection after the call.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attributes,
            &mut status_block,
            ptr::null(),
            FILE_ATTRIBUTE_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            disposition,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        return Err(ntstatus_error(status));
    }
    // SAFETY: successful NtCreateFile returned a fresh handle now owned by File.
    Ok(unsafe { File::from_raw_handle(handle.cast()) })
}

fn open_or_create_private_directory(parent: &File, name: &str, user_sid: &str) -> io::Result<File> {
    let descriptor = private_security_descriptor(user_sid, true)?;
    match open_relative_directory_with(
        parent,
        name,
        FILE_CREATE,
        Some(&descriptor),
        FILE_ADD_SUBDIRECTORY_ACCESS | FILE_LIST_DIRECTORY,
    ) {
        Ok(directory) => {
            verify_private_directory(&directory, user_sid)?;
            Ok(directory)
        }
        Err(error) if matches!(error.raw_os_error(), Some(80 | 183)) => {
            let directory = open_relative_directory(parent, name, true)?;
            verify_private_directory(&directory, user_sid)?;
            Ok(directory)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn create_private_staging_directory(parent: &File, name: &str) -> io::Result<File> {
    let user_sid = current_user_sid()?;
    let descriptor = private_security_descriptor(&user_sid, true)?;
    // Exclusive creation supplies the ACL before the name becomes visible. The returned handle
    // holds the exact directory against rename and permits publication or cleanup by handle.
    open_relative_directory_with(
        parent,
        name,
        FILE_CREATE,
        Some(&descriptor),
        FILE_ADD_SUBDIRECTORY_ACCESS | FILE_ADD_FILE | FILE_LIST_DIRECTORY | DELETE_ACCESS,
    )
}

fn verify_directory_type(directory: &File) -> io::Result<()> {
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            directory.as_raw_handle().cast(),
            FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "path component is not a non-reparse directory",
        ));
    }
    Ok(())
}

fn ntstatus_error(status: i32) -> io::Error {
    io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)
}

pub(crate) fn create_private_staging_file(parent: &File, name: &str) -> io::Result<File> {
    let sid = current_user_sid()?;
    let descriptor = private_security_descriptor(&sid, false)?;
    let file = open_relative(parent, name, FILE_CREATE, Some(&descriptor))?;
    verify_private_file(&file, &sid)?;
    Ok(file)
}

fn open_relative(
    directory: &File,
    name: &str,
    disposition: u32,
    security_descriptor: Option<&LocalSecurityDescriptor>,
) -> io::Result<File> {
    validate_leaf_name(name)?;
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    let byte_length = u16::try_from(
        wide.len()
            .checked_mul(2)
            .ok_or_else(|| invalid_data("name too long"))?,
    )
    .map_err(|_| invalid_data("name too long"))?;
    let mut object_name = UnicodeString {
        length: byte_length,
        maximum_length: byte_length,
        buffer: wide.as_mut_ptr(),
    };
    let object_attributes = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: directory.as_raw_handle().cast(),
        object_name: &mut object_name,
        attributes: OBJ_CASE_INSENSITIVE,
        security_descriptor: security_descriptor.map_or(ptr::null_mut(), |value| value.0),
        security_quality_of_service: ptr::null_mut(),
    };
    let mut handle = ptr::null_mut();
    let mut io_status = IoStatusBlock {
        status: IoStatusValue { status: 0 },
        information: 0,
    };
    let (desired_access, share_access) = if disposition == FILE_CREATE {
        (
            GENERIC_READ | GENERIC_WRITE | DELETE_ACCESS | READ_CONTROL_ACCESS | SYNCHRONIZE_ACCESS,
            FILE_SHARE_READ,
        )
    } else {
        (
            FILE_READ_ATTRIBUTES_ACCESS | READ_CONTROL_ACCESS | SYNCHRONIZE_ACCESS,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
    };
    // SAFETY: object name and attributes remain live for the syscall; RootDirectory is an open
    // directory handle. FILE_OPEN_REPARSE_POINT prevents following an existing reparse entry.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            desired_access,
            &object_attributes,
            &mut io_status,
            ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            share_access,
            disposition,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        // SAFETY: this is the documented NTSTATUS-to-Win32 conversion routine.
        let error = unsafe { RtlNtStatusToDosError(status) };
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    // SAFETY: successful NtCreateFile returned a fresh handle now owned by File.
    Ok(unsafe { File::from_raw_handle(handle.cast()) })
}

fn private_security_descriptor(
    user_sid: &str,
    children_inherit: bool,
) -> io::Result<LocalSecurityDescriptor> {
    let inheritance = if children_inherit { "OICI" } else { "" };
    let sddl = format!("O:{user_sid}D:P(A;{inheritance};FA;;;{user_sid})");
    let wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: wide is NUL-terminated UTF-16 and descriptor receives a LocalAlloc allocation.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(LocalSecurityDescriptor(descriptor))
}

fn current_user_sid() -> io::Result<String> {
    let mut token = ptr::null_mut();
    // SAFETY: GetCurrentProcess returns a pseudo-handle and token receives a new handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = OwnedHandle(token);
    let mut required = 0u32;
    // SAFETY: null/zero length performs the documented size query.
    unsafe {
        GetTokenInformation(token.0, TokenUser, ptr::null_mut(), 0, &mut required);
    }
    if required < size_of::<TOKEN_USER>() as u32 {
        return Err(io::Error::last_os_error());
    }
    let buffer_words = (required as usize).div_ceil(size_of::<usize>());
    let mut buffer = vec![0usize; buffer_words];
    // SAFETY: buffer has the required token information length.
    if unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            required,
            &mut required,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the TokenUser payload starts with an aligned TOKEN_USER structure.
    let token_user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    let mut sid_text = ptr::null_mut();
    // SAFETY: SID is owned by buffer for this conversion call.
    if unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let sid_text = LocalWideString(sid_text);
    let length = unsafe {
        (0..)
            .take_while(|index| *sid_text.0.add(*index) != 0)
            .count()
    };
    let sid_units = unsafe { std::slice::from_raw_parts(sid_text.0, length) };
    String::from_utf16(sid_units)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "SID is not UTF-16"))
}

fn verify_private_directory(directory: &File, user_sid: &str) -> io::Result<()> {
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: tag is writable and the file handle is expected to be a directory handle.
    if unsafe {
        GetFileInformationByHandleEx(
            directory.as_raw_handle().cast(),
            FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "directory handle is not a non-reparse directory",
        ));
    }
    use windows_sys::Win32::Security::{CONTAINER_INHERIT_ACE, OBJECT_INHERIT_ACE};
    verify_private_security(
        directory,
        user_sid,
        (CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE) as u8,
        false,
    )
}

fn verify_private_file(file: &File, user_sid: &str) -> io::Result<()> {
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: tag is writable and file is an open handle.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if tag.FileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "staged file is not a regular non-reparse file",
        ));
    }
    verify_private_security(file, user_sid, 0, false)
}

fn verify_private_descendant(file: &File, user_sid: &str, directory: bool) -> io::Result<()> {
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
    {
        return Err(invalid_data(
            "profile entry type changed or is a reparse point",
        ));
    }
    use windows_sys::Win32::Security::{CONTAINER_INHERIT_ACE, OBJECT_INHERIT_ACE};
    let flags = if directory {
        (CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE) as u8
    } else {
        0
    };
    verify_private_security(file, user_sid, flags, true)
}

fn verify_private_security(
    file: &File,
    user_sid: &str,
    expected_ace_flags: u8,
    allow_inherited: bool,
) -> io::Result<()> {
    let mut owner = ptr::null_mut();
    let mut dacl = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    // SAFETY: handle is live; outputs point into the returned security descriptor allocation.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle().cast(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let descriptor = LocalSecurityDescriptor(descriptor);
    let expected_sid = sid_from_string(user_sid)?;
    // SAFETY: both SID pointers are valid while descriptor and expected_sid are alive.
    if unsafe { windows_sys::Win32::Security::EqualSid(owner, expected_sid.0) } == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "entry owner is not current user",
        ));
    }
    let mut control = 0u16;
    let mut revision = 0u32;
    // SAFETY: descriptor came from successful GetSecurityInfo.
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0
        || (!allow_inherited && control & SE_DACL_PROTECTED == 0)
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "entry DACL is not protected",
        ));
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut actual_dacl = ptr::null_mut();
    // SAFETY: descriptor is valid and all output pointers are writable.
    if unsafe {
        GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut actual_dacl, &mut defaulted)
    } == 0
        || present == 0
        || actual_dacl.is_null()
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "entry DACL is absent",
        ));
    }
    // SAFETY: actual_dacl belongs to descriptor and is a valid ACL.
    if unsafe { (*actual_dacl).AceCount } != 1 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "entry DACL has unexpected ACEs",
        ));
    }
    let mut ace_ptr = ptr::null_mut();
    // SAFETY: index 0 is in the one-entry ACL.
    if unsafe { GetAce(actual_dacl, 0, &mut ace_ptr) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the generated protected DACL has one ACCESS_ALLOWED_ACE.
    let ace = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
    use windows_sys::Win32::Security::INHERITED_ACE;
    if ace.Header.AceType != 0
        || (ace.Header.AceFlags != expected_ace_flags
            && (!allow_inherited
                || ace.Header.AceFlags != (expected_ace_flags | INHERITED_ACE as u8)))
        || ace.Mask != FILE_ALL_ACCESS
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "entry DACL ACE is not a plain allow rule",
        ));
    }
    let ace_sid = (&ace.SidStart as *const u32).cast_mut().cast();
    // SAFETY: SID fields point into the ACL owned by descriptor.
    if unsafe { windows_sys::Win32::Security::EqualSid(ace_sid, expected_sid.0) } == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "entry DACL grants a different SID",
        ));
    }
    Ok(())
}

fn sid_from_string(sid: &str) -> io::Result<LocalSid> {
    let wide: Vec<u16> = sid.encode_utf16().chain(Some(0)).collect();
    let mut parsed = ptr::null_mut();
    // SAFETY: wide is NUL-terminated UTF-16 and parsed receives a LocalAlloc allocation.
    if unsafe {
        windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW(
            wide.as_ptr(),
            &mut parsed,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(LocalSid(parsed))
}

fn validate_leaf_name(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['\\', '/', ':', '\0'])
        || name.encode_utf16().count() * 2 > u16::MAX as usize
    {
        return Err(invalid_data("child name is not a simple relative name"));
    }
    Ok(())
}

fn invalid_data(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn context(error: io::Error, operation: &'static str) -> io::Error {
    io::Error::new(error.kind(), format!("{operation}: {error}"))
}

#[cfg(test)]
mod private_acl_tests {
    use super::*;
    use std::fs;
    use windows_sys::Win32::{
        Security::Authorization::SetNamedSecurityInfoW,
        Security::{PROTECTED_DACL_SECURITY_INFORMATION, UNPROTECTED_DACL_SECURITY_INFORMATION},
    };

    fn set_test_dacl(path: &Path, sddl: &str, protected: bool) {
        let descriptor = private_security_descriptor_from_sddl(sddl);
        let mut present = 0;
        let mut defaulted = 0;
        let mut dacl = ptr::null_mut();
        assert_ne!(
            unsafe {
                GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut dacl, &mut defaulted)
            },
            0
        );
        assert_ne!(present, 0);
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let protection = if protected {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        let status = unsafe {
            SetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | protection,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null(),
            )
        };
        assert_eq!(status, 0, "{}", io::Error::from_raw_os_error(status as i32));
    }

    fn private_security_descriptor_from_sddl(sddl: &str) -> LocalSecurityDescriptor {
        let wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
        let mut descriptor = ptr::null_mut();
        assert_ne!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    ptr::null_mut(),
                )
            },
            0
        );
        LocalSecurityDescriptor(descriptor)
    }

    #[test]
    fn private_root_requires_full_owner_rights_and_child_inheritance() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("profile");
        let root = prepare_data_root(&path).unwrap();
        let sid = current_user_sid().unwrap();
        assert!(root.verify_private().is_ok());

        set_test_dacl(&path, &format!("D:P(A;OICI;FR;;;{sid})"), true);
        assert!(root.verify_private().is_err());
        set_test_dacl(&path, &format!("D:P(A;;FA;;;{sid})"), true);
        assert!(root.verify_private().is_err());

        set_test_dacl(&path, &format!("D:P(A;OICI;FA;;;{sid})"), true);
        root.verify_private().unwrap();
    }

    #[test]
    fn private_tree_rejects_a_shared_nested_file() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("profile");
        let root = prepare_data_root(&path).unwrap();
        let nested = path.join("nested");
        fs::create_dir(&nested).unwrap();
        let file = nested.join("hull.sqlite");
        fs::write(&file, b"disposable test data").unwrap();
        root.verify_private_tree().unwrap();
        let sid = current_user_sid().unwrap();
        set_test_dacl(&file, &format!("D:P(A;;FA;;;{sid})(A;;FR;;;WD)"), true);
        root.verify_private().unwrap();
        assert!(root.verify_private_tree().is_err());
        set_test_dacl(&file, &format!("D:P(A;;FA;;;{sid})"), true);
        root.verify_private_tree().unwrap();
    }
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the process token handle.
        unsafe { CloseHandle(self.0) };
    }
}

struct LocalSecurityDescriptor(*mut c_void);

impl Drop for LocalSecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: the descriptor was allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW
        // or GetSecurityInfo, both of which use LocalAlloc for returned descriptors.
        unsafe { LocalFree(self.0) };
    }
}

struct LocalWideString(*mut u16);

impl Drop for LocalWideString {
    fn drop(&mut self) {
        // SAFETY: ConvertSidToStringSidW allocated this string with LocalAlloc.
        unsafe { LocalFree(self.0.cast()) };
    }
}

struct LocalSid(*mut c_void);

impl Drop for LocalSid {
    fn drop(&mut self) {
        // SAFETY: ConvertStringSidToSidW allocated this SID with LocalAlloc.
        unsafe { LocalFree(self.0) };
    }
}
