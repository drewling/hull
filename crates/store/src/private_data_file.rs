//! Windows handle-relative private data files for callers that already pin a data root.
#![cfg(windows)]

use std::{
    ffi::c_void,
    fmt,
    fs::File,
    io::{self, Read, Write},
    mem::{offset_of, size_of},
    os::windows::io::{AsRawHandle, FromRawHandle},
    ptr,
    sync::Mutex,
};
use windows_sys::Wdk::{
    Foundation::OBJECT_ATTRIBUTES,
    Storage::FileSystem::{
        FILE_RENAME_INFORMATION, FILE_RENAME_INFORMATION_0, FILE_RENAME_POSIX_SEMANTICS,
        FILE_RENAME_REPLACE_IF_EXISTS, FileRenameInformation, FileRenameInformationEx,
        NtCreateFile, NtSetInformationFile,
    },
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, LocalFree, RtlNtStatusToDosError, UNICODE_STRING},
    Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        ConvertStringSidToSidW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
    },
    Security::{
        ACCESS_ALLOWED_ACE, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
        GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetTokenInformation,
        INHERITED_ACE, OWNER_SECURITY_INFORMATION, SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_TAG_INFO, FILE_ID_INFO, FileAttributeTagInfo, FileIdInfo,
        GetFileInformationByHandleEx, LOCKFILE_EXCLUSIVE_LOCK, LockFileEx,
        SetFileInformationByHandle, UnlockFileEx,
    },
    System::{
        IO::{IO_STATUS_BLOCK, OVERLAPPED},
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

const OBJ_CASE_INSENSITIVE: u32 = 0x40;
const FILE_OPEN: u32 = 1;
const FILE_CREATE: u32 = 2;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const FILE_SHARE_DELETE: u32 = 4;
const FILE_READ_DATA: u32 = 1;
const FILE_WRITE_DATA: u32 = 2;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
const DELETE_ACCESS: u32 = 0x0001_0000;
const READ_CONTROL_ACCESS: u32 = 0x0002_0000;
const SYNCHRONIZE_ACCESS: u32 = 0x0010_0000;
const FILE_ALL_ACCESS: u32 = 0x001f_01ff;
const ERROR_FILE_NOT_FOUND: i32 = 2;
const ERROR_PATH_NOT_FOUND: i32 = 3;
const ERROR_ALREADY_EXISTS: i32 = 183;
const ERROR_FILE_EXISTS: i32 = 80;
const MAX_PRIVATE_DATA_FILE_BYTES: usize = 16 * 1024 * 1024;

/// A private data file bound to a cloned handle from a caller-owned pinned data root.
///
/// Keep the associated `DataRootGuard` alive while using this binding. All I/O is relative to
/// the cloned directory handle, never to a reopened path.
pub struct PrivateDataFile {
    root: File,
    user_sid: String,
    root_identity: FileIdentity,
    leaf: String,
}

/// A cooperative whole-file lock rooted at the bound private data file's pinned directory.
pub struct PrivateDataFileLock {
    root: File,
    user_sid: String,
    root_identity: FileIdentity,
    leaf: String,
    session: uuid::Uuid,
    publication: Mutex<()>,
    _lock: FileLock,
}

/// A bounded verified file snapshot. Keep it alive through `PrivateDataFileLock::replace` to
/// deny writes to the old file while the new sibling is atomically installed.
pub struct PrivateDataFileSnapshot {
    leaf: String,
    root_identity: FileIdentity,
    lock_session: Option<uuid::Uuid>,
    entry_identity: Option<FileIdentity>,
    file: Option<File>,
    bytes: Vec<u8>,
}

impl fmt::Debug for PrivateDataFileSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PrivateDataFileSnapshot([REDACTED])")
    }
}

impl PrivateDataFileSnapshot {
    /// Returns verified bytes when the file exists. `None` means absent; an empty file is `Some(&[])`.
    pub fn bytes(&self) -> Option<&[u8]> {
        self.file.as_ref().map(|_| self.bytes.as_slice())
    }
}

impl PrivateDataFile {
    /// Binds one safe leaf name to a clone of the pinned root directory handle.
    pub fn new(root: &File, leaf: &str) -> io::Result<Self> {
        validate_leaf(leaf)?;
        let user_sid = current_user_sid()?;
        verify_private_root(root, &user_sid)?;
        Ok(Self {
            root: root.try_clone()?,
            user_sid,
            root_identity: file_identity(root)?,
            leaf: leaf.to_owned(),
        })
    }

    /// Reads a bounded verified snapshot without acquiring the cooperative writer lock.
    pub fn load(&self, limit: usize) -> io::Result<PrivateDataFileSnapshot> {
        read_snapshot(&self.root, &self.leaf, limit, &self.user_sid)
    }

    /// Acquires an owner-only cross-process lock. Keep the DataRootGuard alive while held.
    pub fn lock(&self, lock_leaf: &str) -> io::Result<PrivateDataFileLock> {
        if self.leaf.eq_ignore_ascii_case(lock_leaf) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "data and lock files must differ",
            ));
        }
        let lock = acquire_lock(&self.root, lock_leaf, &self.user_sid)?;
        Ok(PrivateDataFileLock {
            root: self.root.try_clone()?,
            user_sid: self.user_sid.clone(),
            root_identity: self.root_identity,
            leaf: self.leaf.clone(),
            session: uuid::Uuid::now_v7(),
            publication: Mutex::new(()),
            _lock: lock,
        })
    }
}

impl PrivateDataFileLock {
    /// Reads a bounded snapshot while this object's cooperative lock is held.
    pub fn snapshot(&self, limit: usize) -> io::Result<PrivateDataFileSnapshot> {
        let mut snapshot = read_snapshot(&self.root, &self.leaf, limit, &self.user_sid)?;
        if snapshot.root_identity != self.root_identity {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "snapshot root mismatch",
            ));
        }
        snapshot.lock_session = Some(self.session);
        Ok(snapshot)
    }

    /// Atomically replaces the existing snapshot or create-only publishes an absent file.
    pub fn replace(&self, snapshot: &PrivateDataFileSnapshot, bytes: &[u8]) -> io::Result<()> {
        if snapshot.root_identity != self.root_identity
            || snapshot.leaf != self.leaf
            || snapshot.lock_session != Some(self.session)
            || bytes.len() > MAX_PRIVATE_DATA_FILE_BYTES
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "private snapshot mismatch or size limit exceeded",
            ));
        }
        let _publication = self
            .publication
            .lock()
            .map_err(|_| io::Error::other("private file publication lock is poisoned"))?;
        publish_snapshot(&self.root, snapshot, bytes, &self.user_sid)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileIdentity {
    volume: u64,
    file: [u8; 16],
}

fn file_identity(file: &File) -> io::Result<FileIdentity> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the output structure is writable and `file` is an open handle.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(FileIdentity {
        volume: info.VolumeSerialNumber,
        file: info.FileId.Identifier,
    })
}

#[repr(C)]
struct FileDispositionInfo {
    delete_file: i32,
}

fn acquire_lock(root: &File, lock_leaf: &str, user_sid: &str) -> io::Result<FileLock> {
    const ACCESS: u32 = READ_CONTROL_ACCESS
        | SYNCHRONIZE_ACCESS
        | FILE_READ_ATTRIBUTES
        | FILE_READ_DATA
        | FILE_WRITE_DATA;
    let descriptor = private_security_descriptor(user_sid)?;
    let lock = match open_relative(
        root,
        lock_leaf,
        FILE_CREATE,
        Some(&descriptor),
        ACCESS,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    ) {
        Ok(file) => file,
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS)
            ) =>
        {
            open_relative(
                root,
                lock_leaf,
                FILE_OPEN,
                None,
                ACCESS,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
            )?
        }
        Err(error) => return Err(error),
    };
    verify_private_file(&lock, user_sid, false)?;
    let mut overlapped = OVERLAPPED::default();
    // SAFETY: the lock file handle remains live and overlapped is writable for this call.
    if unsafe {
        LockFileEx(
            lock.as_raw_handle().cast(),
            LOCKFILE_EXCLUSIVE_LOCK,
            0,
            u32::MAX,
            u32::MAX,
            &mut overlapped,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(FileLock { file: lock })
}

fn read_snapshot(
    root: &File,
    leaf: &str,
    max_bytes: usize,
    user_sid: &str,
) -> io::Result<PrivateDataFileSnapshot> {
    if max_bytes == 0 || max_bytes > MAX_PRIVATE_DATA_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "private file limit is invalid",
        ));
    }
    let file = match open_relative(
        root,
        leaf,
        FILE_OPEN,
        None,
        READ_CONTROL_ACCESS | SYNCHRONIZE_ACCESS | FILE_READ_ATTRIBUTES | FILE_READ_DATA,
        // Existing writers must finish before we inspect the bytes, and this handle denies new
        // write handles until the replacement has been atomically published.
        FILE_SHARE_READ | FILE_SHARE_DELETE,
    ) {
        Ok(file) => file,
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
            ) =>
        {
            return Ok(PrivateDataFileSnapshot {
                leaf: leaf.to_owned(),
                root_identity: file_identity(root)?,
                lock_session: None,
                entry_identity: None,
                file: None,
                bytes: Vec::new(),
            });
        }
        Err(error) => return Err(error),
    };
    // Reject reparse entries, wrong owners, and broad DACLs before any configuration bytes are
    // parsed. Keep this same handle live through publication so an already-open writer cannot
    // race the read or compare/update operation.
    verify_private_file(&file, user_sid, true)?;
    let mut reader = file.try_clone()?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut reader)
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "private file exceeds size limit",
        ));
    }
    let entry_identity = file_identity(&file)?;
    Ok(PrivateDataFileSnapshot {
        leaf: leaf.to_owned(),
        root_identity: file_identity(root)?,
        lock_session: None,
        entry_identity: Some(entry_identity),
        file: Some(file),
        bytes,
    })
}

fn publish_snapshot(
    root: &File,
    snapshot: &PrivateDataFileSnapshot,
    bytes: &[u8],
    user_sid: &str,
) -> io::Result<()> {
    let _initial_check = verify_snapshot_name(root, snapshot, user_sid)?;
    let descriptor = private_security_descriptor(user_sid)?;
    let temp_name = format!(".hull-private-{}.tmp", uuid::Uuid::now_v7());
    let mut staged = StagedFile {
        file: open_relative(
            root,
            &temp_name,
            FILE_CREATE,
            Some(&descriptor),
            FILE_READ_DATA
                | FILE_WRITE_DATA
                | READ_CONTROL_ACCESS
                | FILE_READ_ATTRIBUTES
                | DELETE_ACCESS
                | SYNCHRONIZE_ACCESS,
            FILE_SHARE_READ,
        )?,
        published: false,
    };
    verify_private_file(&staged.file, user_sid, false)?;
    staged.file.write_all(bytes)?;
    staged.file.sync_all()?;
    let current = verify_snapshot_name(root, snapshot, user_sid)?;
    // The name check and rename are separate native operations. A same-user actor with directory
    // mutation rights can rebind this leaf in the last interval; POSIX rename still installs a
    // complete file atomically and never truncates a target.
    rename_relative(&staged.file, &snapshot.leaf, snapshot.file.is_some())?;
    staged.published = true;
    drop(current);
    Ok(())
}

fn verify_snapshot_name(
    root: &File,
    snapshot: &PrivateDataFileSnapshot,
    user_sid: &str,
) -> io::Result<Option<File>> {
    match (snapshot.file.is_some(), snapshot.entry_identity) {
        (true, Some(expected)) => {
            let current = open_relative(
                root,
                &snapshot.leaf,
                FILE_OPEN,
                None,
                READ_CONTROL_ACCESS | SYNCHRONIZE_ACCESS | FILE_READ_ATTRIBUTES | FILE_READ_DATA,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            )?;
            verify_private_file(&current, user_sid, true)?;
            if file_identity(&current)? != expected {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "private data file changed since its snapshot",
                ));
            }
            Ok(Some(current))
        }
        (false, None) => match open_relative(
            root,
            &snapshot.leaf,
            FILE_OPEN,
            None,
            READ_CONTROL_ACCESS | SYNCHRONIZE_ACCESS | FILE_READ_ATTRIBUTES | FILE_READ_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        ) {
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "private data file appeared after its snapshot",
            )),
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        },
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "private data snapshot identity is inconsistent",
        )),
    }
}

fn open_relative(
    root: &File,
    leaf: &str,
    disposition: u32,
    descriptor: Option<&LocalSecurityDescriptor>,
    desired_access: u32,
    share_access: u32,
) -> io::Result<File> {
    validate_leaf(leaf)?;
    let mut wide: Vec<u16> = leaf.encode_utf16().collect();
    let byte_length =
        u16::try_from(wide.len() * size_of::<u16>()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let object_name = UNICODE_STRING {
        Length: byte_length,
        MaximumLength: byte_length,
        Buffer: wide.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root.as_raw_handle(),
        ObjectName: &object_name,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: descriptor.map_or(ptr::null(), |value| value.0.cast()),
        SecurityQualityOfService: ptr::null(),
    };
    let mut handle = ptr::null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: all input structures and strings remain live; RootDirectory is a pinned directory
    // handle. FILE_OPEN_REPARSE_POINT ensures an existing reparse entry is opened for rejection.
    let result = unsafe {
        NtCreateFile(
            &mut handle,
            desired_access,
            &attributes,
            &mut status,
            ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            share_access,
            disposition,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            ptr::null(),
            0,
        )
    };
    if result < 0 {
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(result) } as i32,
        ));
    }
    // SAFETY: successful NtCreateFile returned a handle owned by this File.
    let file = unsafe { File::from_raw_handle(handle.cast()) };
    verify_plain_file(&file)?;
    Ok(file)
}

fn rename_relative(file: &File, leaf: &str, replace: bool) -> io::Result<()> {
    validate_leaf(leaf)?;
    let name: Vec<u16> = leaf.encode_utf16().collect();
    let name_bytes = name.len() * size_of::<u16>();
    let total = offset_of!(FILE_RENAME_INFORMATION, FileName) + name_bytes;
    let length = u32::try_from(total).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut storage = vec![0usize; total.div_ceil(size_of::<usize>())];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    let (information_class, flags) = if replace {
        (
            FileRenameInformationEx,
            FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS,
        )
    } else {
        (FileRenameInformation, 0)
    };
    // SAFETY: storage is aligned and sized for the rename header and UTF-16 leaf.
    unsafe {
        ptr::addr_of_mut!((*info).Anonymous).write(FILE_RENAME_INFORMATION_0 { Flags: flags });
        // A single-component null-root rename stays in the pinned source file's parent.
        ptr::addr_of_mut!((*info).RootDirectory).write(ptr::null_mut());
        ptr::addr_of_mut!((*info).FileNameLength).write(name_bytes as u32);
        ptr::copy_nonoverlapping(
            name.as_ptr(),
            ptr::addr_of_mut!((*info).FileName).cast::<u16>(),
            name.len(),
        );
    }
    // SAFETY: the source has DELETE access and the NT rename classes match their structure layout.
    let status = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut IO_STATUS_BLOCK::default(),
            info.cast(),
            length,
            information_class,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(unsafe {
            RtlNtStatusToDosError(status) as i32
        }))
    }
}

fn verify_plain_file(file: &File) -> io::Result<()> {
    let mut attributes = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: attributes is writable and file is a live handle.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileAttributeTagInfo,
            (&mut attributes as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if attributes.FileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "MCP entry is not a plain file",
        ));
    }
    Ok(())
}

fn private_security_descriptor(user_sid: &str) -> io::Result<LocalSecurityDescriptor> {
    let sddl = format!("O:{user_sid}D:P(A;;FA;;;{user_sid})");
    security_descriptor(&sddl)
}

fn security_descriptor(sddl: &str) -> io::Result<LocalSecurityDescriptor> {
    let wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: the SDDL string is NUL-terminated and output is writable.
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
    // SAFETY: GetCurrentProcess is a pseudo-handle; token receives an owned handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = OwnedHandle(token);
    let mut required = 0u32;
    // SAFETY: null/zero performs the documented size query.
    unsafe { GetTokenInformation(token.0, TokenUser, ptr::null_mut(), 0, &mut required) };
    if required < size_of::<TOKEN_USER>() as u32 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0u8; required as usize];
    // SAFETY: buffer has the reported TokenUser size.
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
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    let mut text = ptr::null_mut();
    // SAFETY: SID is live in buffer and text receives a LocalAlloc string.
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let text = LocalWideString(text);
    let length = unsafe { (0..).take_while(|index| *text.0.add(*index) != 0).count() };
    String::from_utf16(unsafe { std::slice::from_raw_parts(text.0, length) })
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid current SID"))
}

fn verify_private_file(file: &File, user_sid: &str, allow_inherited: bool) -> io::Result<()> {
    verify_plain_file(file)?;
    let mut owner = ptr::null_mut();
    let mut dacl = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    // SAFETY: file is live; GetSecurityInfo allocates a descriptor for returned pointers.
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
    let expected = sid_from_string(user_sid)?;
    // SAFETY: owner and expected SID are valid while descriptor and expected remain alive.
    if unsafe { EqualSid(owner, expected.0) } == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "MCP file owner is not current user",
        ));
    }
    let mut control = 0u16;
    let mut revision = 0u32;
    // SAFETY: descriptor came from successful GetSecurityInfo.
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0
        || dacl.is_null()
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private file DACL is unavailable",
        ));
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut actual = ptr::null_mut();
    // SAFETY: descriptor is live and output pointers are writable.
    if unsafe { GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut actual, &mut defaulted) }
        == 0
        || present == 0
        || actual.is_null()
        || unsafe { (*actual).AceCount } != 1
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "MCP file DACL is not owner-only",
        ));
    }
    let mut ace_pointer = ptr::null_mut();
    // SAFETY: index zero exists in the one-ACE DACL.
    if unsafe { GetAce(actual, 0, &mut ace_pointer) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let ace = unsafe { &*ace_pointer.cast::<ACCESS_ALLOWED_ACE>() };
    let sid = (&ace.SidStart as *const u32).cast_mut().cast();
    // Existing files may have inherited the sole owner ACE from the pinned data root.
    // Locks and staged writes always require an explicit protected DACL.
    let protected = control & SE_DACL_PROTECTED != 0 && ace.Header.AceFlags == 0;
    let inherited = allow_inherited
        && control & SE_DACL_PROTECTED == 0
        && u32::from(ace.Header.AceFlags) == INHERITED_ACE;
    // SAFETY: SID pointer belongs to ACL in descriptor.
    if ace.Header.AceType != 0
        || !(protected || inherited)
        || ace.Mask != FILE_ALL_ACCESS
        || unsafe { EqualSid(sid, expected.0) } == 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "MCP file DACL is not owner-only",
        ));
    }
    Ok(())
}

fn verify_private_root(root: &File, user_sid: &str) -> io::Result<()> {
    let mut attributes = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: attributes is writable and root is a live pinned directory handle.
    if unsafe {
        GetFileInformationByHandleEx(
            root.as_raw_handle().cast(),
            FileAttributeTagInfo,
            (&mut attributes as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if attributes.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || attributes.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "data root is not a plain directory",
        ));
    }
    let mut owner = ptr::null_mut();
    let mut dacl = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    // SAFETY: root is live; returned owner and DACL pointers belong to descriptor.
    let status = unsafe {
        GetSecurityInfo(
            root.as_raw_handle().cast(),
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
    let expected = sid_from_string(user_sid)?;
    let system = sid_from_string("S-1-5-18")?;
    let admins = sid_from_string("S-1-5-32-544")?;
    // SAFETY: both SID pointers are live during comparison.
    if unsafe { EqualSid(owner, expected.0) } == 0 || dacl.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "data root owner or DACL is invalid",
        ));
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut actual = ptr::null_mut();
    // SAFETY: descriptor is live and output pointers are writable.
    if unsafe { GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut actual, &mut defaulted) }
        == 0
        || present == 0
        || actual.is_null()
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "data root DACL is invalid",
        ));
    }
    const MUTATION: u32 = 0x0001_0000
        | 0x0004_0000
        | 0x0008_0000
        | 0x4000_0000
        | 0x1000_0000
        | 0x0000_0002
        | 0x0000_0004
        | 0x0000_0040
        | 0x0000_0010
        | 0x0000_0100;
    let count = unsafe { (*actual).AceCount };
    for index in 0..count {
        let mut pointer = ptr::null_mut();
        // SAFETY: index is less than ACE count from this live ACL.
        if unsafe { GetAce(actual, u32::from(index), &mut pointer) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let ace = unsafe { &*pointer.cast::<ACCESS_ALLOWED_ACE>() };
        if ace.Header.AceType == 1 {
            continue;
        }
        if ace.Header.AceType != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "data root DACL has an unsupported ACE",
            ));
        }
        let sid = (&ace.SidStart as *const u32).cast_mut().cast();
        // SAFETY: SID belongs to the ACE in the live ACL.
        let trusted = unsafe {
            EqualSid(sid, expected.0) != 0
                || EqualSid(sid, system.0) != 0
                || EqualSid(sid, admins.0) != 0
        };
        if !trusted && ace.Mask & MUTATION != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "data root grants another SID directory mutation access",
            ));
        }
    }
    Ok(())
}

fn sid_from_string(value: &str) -> io::Result<LocalSid> {
    let wide: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let mut sid = ptr::null_mut();
    // SAFETY: input SID is NUL-terminated and output receives a LocalAlloc value.
    if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(LocalSid(sid))
}

fn validate_leaf(value: &str) -> io::Result<()> {
    if value.is_empty()
        || value.contains(['\\', '/', ':', '\0'])
        || value.encode_utf16().count() * 2 > u16::MAX as usize
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

struct FileLock {
    file: File,
}
impl Drop for FileLock {
    fn drop(&mut self) {
        let mut overlapped = OVERLAPPED::default();
        // SAFETY: this handle owns the byte-range lock and the zero offset matches acquisition.
        unsafe {
            UnlockFileEx(
                self.file.as_raw_handle().cast(),
                0,
                u32::MAX,
                u32::MAX,
                &mut overlapped,
            )
        };
    }
}

struct StagedFile {
    file: File,
    published: bool,
}
impl Drop for StagedFile {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        let disposition = FileDispositionInfo { delete_file: 1 };
        // SAFETY: staging handle was opened with DELETE access and disposition matches Win32 ABI.
        unsafe {
            SetFileInformationByHandle(
                self.file.as_raw_handle().cast(),
                4,
                (&disposition as *const FileDispositionInfo).cast(),
                size_of::<FileDispositionInfo>() as u32,
            );
        }
    }
}

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
struct LocalSecurityDescriptor(*mut c_void);
impl Drop for LocalSecurityDescriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}
struct LocalWideString(*mut u16);
impl Drop for LocalWideString {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0.cast()) };
    }
}
struct LocalSid(*mut c_void);
impl Drop for LocalSid {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::{
        Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE},
        Security::SECURITY_ATTRIBUTES,
        Storage::FileSystem::{
            CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        },
    };

    fn private_root() -> (
        tempfile::TempDir,
        std::path::PathBuf,
        crate::DataRootGuard,
        File,
    ) {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("private-root");
        let guard = crate::prepare_data_root(&path).unwrap();
        let root = guard.try_clone_directory().unwrap();
        (scratch, path, guard, root)
    }

    #[test]
    fn owner_only_snapshot_create_replace_and_empty_are_distinguished() {
        let (_scratch, _path, _guard, root) = private_root();
        let file = PrivateDataFile::new(&root, "credentials.bin").unwrap();
        let lock = file.lock("credentials.lock").unwrap();
        let absent = lock.snapshot(1024).unwrap();
        assert_eq!(absent.bytes(), None);
        lock.replace(&absent, b"encrypted synthetic snapshot")
            .unwrap();
        let existing = lock.snapshot(1024).unwrap();
        assert_eq!(existing.bytes(), Some(&b"encrypted synthetic snapshot"[..]));
        lock.replace(&existing, b"").unwrap();
        let empty = file.load(1024).unwrap();
        assert_eq!(empty.bytes(), Some(&b""[..]));
    }

    #[test]
    fn inherited_owner_only_file_can_be_read_and_replaced() {
        let (_scratch, path, _guard, root) = private_root();
        let leaf = "configuration.json";
        let file_path = path.join(leaf);
        let sid = current_user_sid().unwrap();
        let descriptor = security_descriptor(&format!("O:{sid}D:(A;ID;FA;;;{sid})")).unwrap();
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        let wide: Vec<u16> = file_path.as_os_str().encode_wide().chain(Some(0)).collect();
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                &mut attributes,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        assert_ne!(handle, INVALID_HANDLE_VALUE);
        let mut original = unsafe { File::from_raw_handle(handle.cast()) };
        original.write_all(b"legacy configuration").unwrap();
        drop(original);
        let file = PrivateDataFile::new(&root, leaf).unwrap();
        assert_eq!(
            file.load(1024).unwrap().bytes(),
            Some(&b"legacy configuration"[..])
        );
        let lock = file.lock("configuration.lock").unwrap();
        let snapshot = lock.snapshot(1024).unwrap();
        lock.replace(&snapshot, b"updated configuration").unwrap();
        assert_eq!(
            std::fs::read(path.join(leaf)).unwrap(),
            b"updated configuration"
        );
    }

    #[test]
    fn broad_existing_file_is_refused_without_read_or_replacement() {
        let (_scratch, path, _guard, root) = private_root();
        let file_path = path.join("credentials.bin");
        let sid = current_user_sid().unwrap();
        let descriptor =
            security_descriptor(&format!("O:{sid}D:P(A;;FA;;;{sid})(A;;FA;;;WD)")).unwrap();
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        let wide: Vec<u16> = file_path.as_os_str().encode_wide().chain(Some(0)).collect();
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                &mut attributes,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        assert_ne!(handle, INVALID_HANDLE_VALUE);
        let mut original = unsafe { File::from_raw_handle(handle.cast()) };
        original.write_all(b"synthetic legacy bytes").unwrap();
        original.sync_all().unwrap();
        drop(original);

        let file = PrivateDataFile::new(&root, "credentials.bin").unwrap();
        let error = file.load(1024).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read(file_path).unwrap(), b"synthetic legacy bytes");
    }

    #[test]
    fn snapshot_from_another_bound_leaf_is_rejected() {
        let (_scratch, _path, _guard, root) = private_root();
        let first = PrivateDataFile::new(&root, "first.bin").unwrap();
        let second = PrivateDataFile::new(&root, "second.bin").unwrap();
        let first_lock = first.lock("first.lock").unwrap();
        let second_lock = second.lock("second.lock").unwrap();
        let first_snapshot = first_lock.snapshot(1024).unwrap();
        let error = second_lock
            .replace(&first_snapshot, b"synthetic")
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn snapshot_cannot_be_reused_or_crossed_between_locks() {
        let (_scratch, path, _guard, root) = private_root();
        let first_file = PrivateDataFile::new(&root, "same.bin").unwrap();
        let second_file = PrivateDataFile::new(&root, "same.bin").unwrap();
        let first_lock = first_file.lock("first.lock").unwrap();
        let second_lock = second_file.lock("second.lock").unwrap();
        let absent = first_lock.snapshot(1024).unwrap();
        first_lock.replace(&absent, b"initial value").unwrap();
        let snapshot = first_lock.snapshot(1024).unwrap();
        first_lock.replace(&snapshot, b"first value").unwrap();
        let stale = first_lock.replace(&snapshot, b"stale value").unwrap_err();
        assert_eq!(stale.kind(), io::ErrorKind::AlreadyExists);
        let wrong_lock = second_lock
            .replace(&snapshot, b"cross-lock value")
            .unwrap_err();
        assert_eq!(wrong_lock.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(
            std::fs::read(path.join("same.bin")).unwrap(),
            b"first value"
        );
    }

    #[test]
    fn shared_writer_lock_accepts_only_one_replacement_of_the_same_snapshot() {
        let (_scratch, _path, _guard, root) = private_root();
        let file = PrivateDataFile::new(&root, "shared.bin").unwrap();
        let lock = file.lock("shared.lock").unwrap();
        let absent = lock.snapshot(1024).unwrap();
        lock.replace(&absent, b"initial").unwrap();
        let snapshot = lock.snapshot(1024).unwrap();
        let results = std::thread::scope(|scope| {
            let first = scope.spawn(|| lock.replace(&snapshot, b"first"));
            let second = scope.spawn(|| lock.replace(&snapshot, b"second"));
            [first.join().unwrap(), second.join().unwrap()]
        });
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(results.iter().any(|result| {
            result
                .as_ref()
                .is_err_and(|error| error.kind() == io::ErrorKind::AlreadyExists)
        }));
        assert_eq!(
            format!("{snapshot:?}"),
            "PrivateDataFileSnapshot([REDACTED])"
        );
    }
}
