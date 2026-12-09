#![cfg(windows)]

use std::{
    ffi::c_void,
    fs::File,
    io::{self, Read, Write},
    mem::{offset_of, size_of},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf},
    ptr,
};

use super::{CursorKeyFile, KEY_LENGTH};
use hull_dpapi::{MAX_ENVELOPE_BYTES, Purpose, protect_current_user, unprotect_current_user};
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
        CreateFileW, FILE_ADD_FILE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FileAttributeTagInfo, FileIdInfo,
        GetFileInformationByHandleEx, SetFileInformationByHandle,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};
use zeroize::Zeroizing;

const KEY_NAME: &str = "hull.task-result-cursor-key";
const TEMP_PREFIX: &str = ".hull.task-result-cursor-key.tmp.";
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
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const DELETE_ACCESS: u32 = 0x0001_0000;
const READ_CONTROL_ACCESS: u32 = 0x0002_0000;
const SYNCHRONIZE_ACCESS: u32 = 0x0010_0000;
const WRITE_DAC_ACCESS: u32 = 0x0004_0000;
const WRITE_OWNER_ACCESS: u32 = 0x0008_0000;
const GENERIC_WRITE_ACCESS: u32 = 0x4000_0000;
const GENERIC_ALL_ACCESS: u32 = 0x1000_0000;
const DIRECTORY_MUTATION_ACCESS: u32 = DELETE_ACCESS
    | WRITE_DAC_ACCESS
    | WRITE_OWNER_ACCESS
    | GENERIC_WRITE_ACCESS
    | GENERIC_ALL_ACCESS
    | 0x0000_0002 // FILE_ADD_FILE
    | 0x0000_0004 // FILE_ADD_SUBDIRECTORY
    | 0x0000_0040 // FILE_DELETE_CHILD
    | 0x0000_0010 // FILE_WRITE_EA
    | 0x0000_0100; // FILE_WRITE_ATTRIBUTES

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
    fn NtSetInformationFile(
        file_handle: HANDLE,
        io_status_block: *mut IoStatusBlock,
        file_information: *mut c_void,
        length: u32,
        file_information_class: i32,
    ) -> i32;
}

#[repr(C)]
struct NtFileRenameInformation {
    replace_if_exists: u8,
    root_directory: HANDLE,
    file_name_length: u32,
    file_name: [u16; 1],
}

/// Loads the stable sidecar key, creating and atomically publishing one when absent.
///
/// The directory handle must refer to a trusted private directory. This function validates its
/// owner-only DACL and reparse/directory attributes, then uses that handle as `RootDirectory` for
/// every child open and the final relative rename. It never resolves a child through a path.
///
/// # Errors
/// Returns an error for invalid directory identity/security, an unsafe or malformed sidecar,
/// DPAPI failure, I/O failure, or a filesystem that cannot perform the no-replace relative rename.
fn load_or_create_key(directory: &File) -> io::Result<[u8; KEY_LENGTH]> {
    load_or_create_key_with_hook(directory, || Ok(()))
}

/// Keeps the database parent chain pinned while exposing the private sidecar directory.
pub(super) struct PinnedDatabaseKeyDirectory {
    directory: File,
    _ancestor_handles: Vec<File>,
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
        match open_database_parent(&path) {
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

impl PinnedDatabaseKeyDirectory {
    fn load_or_create_key(&self) -> io::Result<[u8; KEY_LENGTH]> {
        load_or_create_key(&self.directory)
    }
}

/// Opens or creates a per-database protected key directory using the database's physical file ID.
///
/// The database path is made absolute lexically, then every parent prefix is opened with
/// `FILE_FLAG_OPEN_REPARSE_POINT`. Each acquired handle denies delete sharing and remains held in
/// the returned guard, preventing a later ancestor rename or rebind. The database file itself is
/// opened relative to the pinned parent and queried for `FILE_ID_INFO`. The private key directory
/// is opened or created relative to that same parent handle.
///
/// # Errors
/// Returns an error when the path is not a local drive path, a component is missing/reparse,
/// the database filesystem lacks file IDs, or the database parent is not safe to hold a private
/// key directory.
fn open_database_key_directory(database_path: &Path) -> io::Result<PinnedDatabaseKeyDirectory> {
    let absolute = std::path::absolute(database_path)
        .map_err(|error| context(error, "resolve absolute database path"))?;
    let (parent, leaf, mut ancestors) = open_database_parent(&absolute)
        .map_err(|error| context(error, "open database parent by handle"))?;
    let user_sid = current_user_sid()?;
    verify_parent_for_private_child(&parent, &user_sid)
        .map_err(|error| context(error, "verify database parent ACL"))?;
    let database = open_relative(&parent, &leaf, FILE_OPEN, None)
        .map_err(|error| context(error, "open database file relative to pinned parent"))?;
    verify_plain_file(&database)?;
    let mut identity = FILE_ID_INFO::default();
    // SAFETY: identity is writable and database is the opened non-reparse file handle.
    if unsafe {
        GetFileInformationByHandleEx(
            database.as_raw_handle().cast(),
            FileIdInfo,
            (&mut identity as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut name = format!("cursor-key-v1-{:016x}-", identity.VolumeSerialNumber);
    for byte in identity.FileId.Identifier {
        name.push_str(&format!("{byte:02x}"));
    }
    let directory = open_or_create_private_directory(&parent, &name, &user_sid)
        .map_err(|error| context(error, "create or open private cursor-key directory"))?;
    ancestors.push(parent);
    Ok(PinnedDatabaseKeyDirectory {
        directory,
        _ancestor_handles: ancestors,
    })
}

impl CursorKeyFile {
    pub(crate) fn open_for_database(database_path: &Path) -> io::Result<Self> {
        Ok(Self {
            key_directory: open_database_key_directory(database_path)?,
        })
    }

    pub(super) fn load_or_create_key(&self) -> Result<[u8; KEY_LENGTH], crate::StoreError> {
        self.key_directory
            .load_or_create_key()
            .map_err(|_| crate::StoreError::Read(crate::ReadErrorKind::CursorSigningUnavailable))
    }
}

fn open_database_parent(database_path: &Path) -> io::Result<(File, String, Vec<File>)> {
    let components: Vec<_> = database_path.components().collect();
    let mut prefix = None;
    let mut normal = Vec::new();
    for component in components {
        match component {
            Component::Prefix(value) => prefix = Some(value),
            Component::RootDir => {}
            Component::Normal(name) => normal.push(name.to_owned()),
            Component::CurDir | Component::ParentDir => {
                return Err(invalid_data(
                    "absolute database path contains a relative component",
                ));
            }
        }
    }
    let Some(prefix) = prefix else {
        return Err(invalid_data("database path is not a drive path"));
    };
    if !matches!(
        prefix.kind(),
        std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
    ) || normal.is_empty()
    {
        return Err(invalid_data("database path must be on a local drive"));
    }
    let leaf = normal
        .pop()
        .and_then(|name| name.into_string().ok())
        .ok_or_else(|| invalid_data("database filename is not valid Unicode"))?;
    validate_leaf_name(&leaf)?;
    let parent_count = normal.len();
    if parent_count == 0 {
        return Err(invalid_data("database must be below a drive root"));
    }
    let mut path = PathBuf::from(prefix.as_os_str());
    path.push("\\");
    let mut pinned = Vec::new();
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
        .ok_or_else(|| invalid_data("database parent is absent"))?;
    Ok((directory, leaf, pinned))
}

fn open_relative_directory(parent: &File, name: &str, writable: bool) -> io::Result<File> {
    let extra_access = if writable {
        FILE_ADD_SUBDIRECTORY_ACCESS
    } else {
        0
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
        FILE_ADD_SUBDIRECTORY_ACCESS,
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

fn verify_parent_for_private_child(parent: &File, user_sid: &str) -> io::Result<()> {
    verify_directory_type(parent)?;
    let (owner, dacl, descriptor) = query_security(parent)?;
    let descriptor = LocalSecurityDescriptor(descriptor);
    let user = sid_from_string(user_sid)?;
    // SAFETY: owner and expected SID are valid while the descriptor and user SID remain alive.
    if unsafe { windows_sys::Win32::Security::EqualSid(owner, user.0) } == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "database parent is not owned by current user",
        ));
    }
    verify_parent_acl(dacl, user_sid)?;
    drop(descriptor);
    Ok(())
}

fn verify_parent_acl(
    dacl: *mut windows_sys::Win32::Security::ACL,
    user_sid: &str,
) -> io::Result<()> {
    if dacl.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "database parent has no DACL",
        ));
    }
    let user = sid_from_string(user_sid)?;
    let system = sid_from_string("S-1-5-18")?;
    let administrators = sid_from_string("S-1-5-32-544")?;
    let count = unsafe { (*dacl).AceCount };
    for index in 0..count {
        let mut ace_ptr = ptr::null_mut();
        if unsafe { GetAce(dacl, u32::from(index), &mut ace_ptr) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let ace = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
        match ace.Header.AceType {
            1 => continue, // ACCESS_DENIED_ACE_TYPE only removes rights.
            0 => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "database parent has an unsupported ACL rule",
                ));
            }
        }
        let ace_sid = (&ace.SidStart as *const u32).cast_mut().cast();
        let trusted = unsafe {
            windows_sys::Win32::Security::EqualSid(ace_sid, user.0) != 0
                || windows_sys::Win32::Security::EqualSid(ace_sid, system.0) != 0
                || windows_sys::Win32::Security::EqualSid(ace_sid, administrators.0) != 0
        };
        if !trusted && ace.Mask & DIRECTORY_MUTATION_ACCESS != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "database parent grants another SID directory mutation access",
            ));
        }
    }
    Ok(())
}

fn verify_plain_file(file: &File) -> io::Result<()> {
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
    if tag.FileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "database path is not a non-reparse file",
        ));
    }
    Ok(())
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

fn query_security(
    file: &File,
) -> io::Result<(
    *mut c_void,
    *mut windows_sys::Win32::Security::ACL,
    *mut c_void,
)> {
    let mut owner = ptr::null_mut();
    let mut dacl = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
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
    Ok((owner, dacl, descriptor))
}

fn ntstatus_error(status: i32) -> io::Error {
    io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)
}

fn load_or_create_key_with_hook(
    directory: &File,
    after_missing: impl FnOnce() -> io::Result<()>,
) -> io::Result<[u8; KEY_LENGTH]> {
    let user_sid = current_user_sid()?;
    verify_private_directory(directory, &user_sid)?;
    if let Some(key) = read_key(directory, &user_sid)? {
        return Ok(key);
    }
    after_missing()?;
    create_key(directory, &user_sid)
}

fn read_key(directory: &File, user_sid: &str) -> io::Result<Option<[u8; KEY_LENGTH]>> {
    let file = match open_relative(directory, KEY_NAME, FILE_OPEN, None) {
        Ok(file) => file,
        Err(error)
            if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32)
                || error.raw_os_error() == Some(ERROR_PATH_NOT_FOUND as i32) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    verify_private_file(&file, user_sid)?;
    let mut envelope = Vec::new();
    file.take(MAX_ENVELOPE_BYTES as u64 + 1)
        .read_to_end(&mut envelope)?;
    let plaintext = unprotect_current_user(Purpose::TaskResultCursorKey, &envelope, KEY_LENGTH)?;
    if plaintext.len() != KEY_LENGTH {
        return Err(invalid_data("cursor key sidecar does not contain 32 bytes"));
    }
    let mut key = [0u8; KEY_LENGTH];
    key.copy_from_slice(&plaintext);
    Ok(Some(key))
}

fn create_key(directory: &File, user_sid: &str) -> io::Result<[u8; KEY_LENGTH]> {
    let mut key = Zeroizing::new([0u8; KEY_LENGTH]);
    getrandom::fill(&mut *key).map_err(|_| io::Error::other("secure randomness unavailable"))?;
    let envelope = protect_current_user(Purpose::TaskResultCursorKey, &*key)?;
    let (_temporary_name, mut temporary) = create_temporary(directory, user_sid)?;
    let mut published = false;
    let install_result = (|| {
        temporary.write_all(&envelope)?;
        temporary.sync_all()?;
        match rename_no_replace_same_parent(&temporary, KEY_NAME) {
            Ok(()) => {
                published = true;
                let installed = read_key(directory, user_sid)?.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "published cursor key disappeared")
                })?;
                if installed != *key {
                    return Err(invalid_data("published cursor key identity changed"));
                }
                Ok(installed)
            }
            Err(rename_error) => match read_key(directory, user_sid)? {
                Some(existing) => {
                    delete_on_close(&temporary);
                    Ok(existing)
                }
                None => Err(rename_error),
            },
        }
    })();
    if install_result.is_err() && !published {
        delete_on_close(&temporary);
    }
    install_result
}

fn create_temporary(directory: &File, user_sid: &str) -> io::Result<(String, File)> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| io::Error::other("secure randomness unavailable"))?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let name = format!("{TEMP_PREFIX}{}.{suffix}", std::process::id());
    let descriptor = private_security_descriptor(user_sid, false)?;
    let file = open_relative(directory, &name, FILE_CREATE, Some(&descriptor))?;
    verify_private_file(&file, user_sid)?;
    Ok((name, file))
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
            GENERIC_READ | READ_CONTROL_ACCESS | SYNCHRONIZE_ACCESS,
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

fn rename_no_replace_same_parent(file: &File, name: &str) -> io::Result<()> {
    validate_leaf_name(name)?;
    let wide: Vec<u16> = name.encode_utf16().collect();
    let filename_bytes =
        u32::try_from(wide.len() * size_of::<u16>()).map_err(|_| invalid_data("name too long"))?;
    let total_bytes =
        offset_of!(NtFileRenameInformation, file_name) + wide.len() * size_of::<u16>();
    let word_count = total_bytes.div_ceil(size_of::<usize>());
    let mut storage = vec![0usize; word_count];
    let info = storage.as_mut_ptr().cast::<NtFileRenameInformation>();
    // SAFETY: storage is aligned and sized for the fixed header plus FileName bytes.
    unsafe {
        (*info).replace_if_exists = 0;
        // A simple name with a null RootDirectory keeps the rename in the source file's current
        // parent directory. The source was created relative to this pinned directory handle.
        (*info).root_directory = ptr::null_mut();
        (*info).file_name_length = filename_bytes;
        ptr::copy_nonoverlapping(wide.as_ptr(), (*info).file_name.as_mut_ptr(), wide.len());
    }
    let mut io_status = IoStatusBlock {
        status: IoStatusValue { status: 0 },
        information: 0,
    };
    // SAFETY: the source handle is the relative-created temp file. A simple target name with
    // null RootDirectory retains its current parent; ReplaceIfExists=FALSE makes publish no-replace.
    let status = unsafe {
        NtSetInformationFile(
            file.as_raw_handle().cast(),
            &mut io_status,
            info.cast(),
            total_bytes as u32,
            10, // FileRenameInformation
        )
    };
    if status < 0 {
        // SAFETY: documented conversion from NTSTATUS to a Win32 error code.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    Ok(())
}

fn delete_on_close(file: &File) {
    #[repr(C)]
    struct FileDispositionInfo {
        delete_file: bool,
    }
    let disposition = FileDispositionInfo { delete_file: true };
    // SAFETY: the file was created with DELETE access and the structure matches the Win32 ABI.
    unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle().cast(),
            windows_sys::Win32::Storage::FileSystem::FileDispositionInfo,
            (&disposition as *const FileDispositionInfo).cast(),
            size_of::<FileDispositionInfo>() as u32,
        );
    }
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
    let mut buffer = vec![0u8; required as usize];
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
            "cursor key entry is not a regular non-reparse file",
        ));
    }
    verify_private_security(file, user_sid, 0)
}

fn verify_private_security(file: &File, user_sid: &str, allowed_ace_flags: u8) -> io::Result<()> {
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
        || control & SE_DACL_PROTECTED == 0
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
    if ace.Header.AceType != 0 || ace.Header.AceFlags & !allowed_ace_flags != 0 {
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

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        os::windows::{ffi::OsStrExt, io::FromRawHandle},
        sync::{Arc, Barrier},
        thread,
    };
    use windows_sys::Win32::{
        Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE},
        Security::SECURITY_ATTRIBUTES,
        Storage::FileSystem::{
            CreateDirectoryW, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        },
    };

    pub(crate) struct TestDirectory {
        path: std::path::PathBuf,
        handle: File,
        _temp: tempfile::TempDir,
    }

    impl TestDirectory {
        pub(crate) fn path(&self) -> &Path {
            &self.path
        }
    }

    pub(crate) fn private_test_directory() -> TestDirectory {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("private-key-directory");
        let sid = current_user_sid().unwrap();
        let descriptor = private_security_descriptor(&sid, false).unwrap();
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        let path_wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: path, security descriptor, and attributes remain live through directory creation.
        assert_ne!(
            unsafe { CreateDirectoryW(path_wide.as_ptr(), &mut attributes) },
            0
        );
        // SAFETY: open the created directory itself without following a reparse point.
        let handle = unsafe {
            CreateFileW(
                path_wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                windows_sys::Win32::Storage::FileSystem::OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                ptr::null_mut(),
            )
        };
        assert_ne!(handle, INVALID_HANDLE_VALUE);
        TestDirectory {
            path,
            // SAFETY: CreateFileW returned an owned directory handle.
            handle: unsafe { File::from_raw_handle(handle.cast()) },
            _temp: temp,
        }
    }

    #[test]
    fn creates_and_pins_nested_private_data_root_directories() {
        let scratch = tempfile::tempdir().unwrap();
        let parent = scratch.path().join("missing parent");
        let data = parent.join("Hull data");
        let guard = prepare_data_root(&data).unwrap();
        let sid = current_user_sid().unwrap();
        let root = guard.try_clone_directory().unwrap();
        verify_private_directory(&root, &sid).unwrap();
        assert!(std::fs::rename(&parent, scratch.path().join("moved")).is_err());
        drop(root);
        drop(guard);
        std::fs::rename(&parent, scratch.path().join("moved")).unwrap();
    }

    #[test]
    fn creates_and_reopens_a_stable_dpapi_key() {
        let directory = private_test_directory();
        let first = load_or_create_key(&directory.handle).unwrap();
        let second = load_or_create_key(&directory.handle).unwrap();
        assert!(first == second);
        assert!(directory.path.join(KEY_NAME).exists());
    }

    #[test]
    fn database_identity_keeps_key_stable_and_separates_distinct_databases() {
        let directory = private_test_directory();
        let first_database = directory.path.join("first.sqlite");
        let second_database = directory.path.join("second.sqlite");
        std::fs::write(&first_database, b"synthetic database one").unwrap();
        std::fs::write(&second_database, b"synthetic database two").unwrap();

        let first_directory = open_database_key_directory(&first_database).unwrap();
        let first_key = first_directory.load_or_create_key().unwrap();
        let renamed = directory.path.with_extension("moved");
        assert!(std::fs::rename(&directory.path, &renamed).is_err());
        drop(first_directory);
        let reopened_directory = open_database_key_directory(&first_database).unwrap();
        let reopened_key = reopened_directory.load_or_create_key().unwrap();
        assert!(first_key == reopened_key);

        let second_directory = open_database_key_directory(&second_database).unwrap();
        let second_key = second_directory.load_or_create_key().unwrap();
        assert!(first_key != second_key);
        assert_eq!(std::fs::read_dir(&directory.path).unwrap().count(), 4);
    }

    #[test]
    fn concurrent_creators_return_the_same_published_key() {
        let test_directory = private_test_directory();
        let directory = Arc::new(test_directory.handle.try_clone().unwrap());
        let barrier = Arc::new(Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let directory = Arc::clone(&directory);
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    load_or_create_key_with_hook(&directory, || {
                        barrier.wait();
                        Ok(())
                    })
                    .unwrap()
                })
            })
            .collect();
        let keys: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert!(keys.iter().all(|key| key == &keys[0]));
        assert_eq!(std::fs::read_dir(&test_directory.path).unwrap().count(), 1);
    }

    #[test]
    fn malformed_existing_entry_is_preserved() {
        let directory = private_test_directory();
        let (name, mut file) =
            create_temporary(&directory.handle, &current_user_sid().unwrap()).unwrap();
        file.write_all(b"synthetic malformed sidecar").unwrap();
        file.sync_all().unwrap();
        rename_no_replace_same_parent(&file, KEY_NAME).unwrap();
        drop(file);
        assert!(load_or_create_key(&directory.handle).is_err());
        let mut readback = open_relative(&directory.handle, KEY_NAME, FILE_OPEN, None).unwrap();
        let mut bytes = Vec::new();
        readback.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"synthetic malformed sidecar");
        assert!(!directory.path.join(&name).exists());
    }
}

#[cfg(test)]
mod store_signing_tests {
    use super::tests::private_test_directory;
    use crate::{Store, StoreError};

    #[test]
    fn windows_cursor_signing_survives_reopen_and_isolated_by_database_identity() {
        let directory = private_test_directory();
        let first_database = directory.path().join("first.sqlite");
        let second_database = directory.path().join("second.sqlite");
        let payload = b"synthetic cursor payload";

        let first = Store::open(&first_database).unwrap();
        let key = first.inner.cursor_key_file.as_ref().unwrap();
        let encoded = key.sign(payload).unwrap();
        key.verify(payload, &encoded).unwrap();
        drop(first);

        let reopened = Store::open(&first_database).unwrap();
        let key = reopened.inner.cursor_key_file.as_ref().unwrap();
        key.verify(payload, &encoded).unwrap();
        drop(reopened);

        std::fs::rename(&first_database, &second_database).unwrap();
        let second = Store::open(&first_database).unwrap();
        let key = second.inner.cursor_key_file.as_ref().unwrap();
        assert!(matches!(
            key.verify(payload, &encoded),
            Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor))
        ));
        let second_encoded = key.sign(payload).unwrap();
        assert_ne!(encoded, second_encoded);
    }
}
