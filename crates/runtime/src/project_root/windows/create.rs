use super::reject_reparse;
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions, OpenOptionsExt};
use hull_core::ContentHash;
use sha2::{Digest as _, Sha256};
use std::{
    ffi::c_void,
    fs::File,
    io::{self, Read, Write as _},
    mem::{offset_of, size_of},
    os::windows::io::AsRawHandle,
    ptr,
};
use windows_sys::{
    Wdk::Storage::FileSystem::{
        FILE_RENAME_INFORMATION, FILE_RENAME_INFORMATION_0, FILE_RENAME_POSIX_SEMANTICS,
        FILE_RENAME_REPLACE_IF_EXISTS, FileRenameInformation, FileRenameInformationEx,
        NtSetInformationFile,
    },
    Win32::{
        Foundation::{LocalFree, RtlNtStatusToDosError},
        Security::{
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo,
                SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        },
        Storage::FileSystem::{
            DELETE, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
            FILE_DISPOSITION_INFO_EX, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FileDispositionInfoEx, SYNCHRONIZE,
            SetFileInformationByHandle,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

/// Publishes a complete file relative to a pinned directory, with replacement disabled.
pub(crate) fn create_file(parent: &File, leaf: &str, content: &[u8]) -> io::Result<()> {
    if !valid_file_component(leaf) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let directory = Dir::from_std_file(parent.try_clone()?);
    StagedFile::new(&directory, content)?.publish(leaf, false)
}

pub(super) fn create_file_from_reader<R: Read>(
    parent: &Dir,
    leaf: &str,
    content: &mut R,
) -> io::Result<ContentHash> {
    let staged = StagedFile::from_reader(parent, content)?;
    let hash = staged.hash.clone().ok_or(io::ErrorKind::InvalidData)?;
    staged.publish(leaf, false)?;
    Ok(hash)
}

/// Holds the entry against writers and renames while checking its identity and hash.
pub(super) fn delete_expected(
    parent: &Dir,
    identity: &super::WindowsClaimIdentity,
    expected: &ContentHash,
) -> io::Result<bool> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .access_mode(FILE_GENERIC_READ | FILE_READ_ATTRIBUTES | DELETE | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ);
    let mut target = parent
        .open_with(&identity.canonical_leaf, &options)?
        .into_std();
    if !reject_reparse(target.metadata()?)?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let actual = super::WindowsClaimIdentity::for_existing_entry(
        &parent.try_clone()?.into_std_file(),
        &target,
    )?;
    if actual != *identity || file_hash(&mut target)? != *expected {
        return Ok(false);
    }
    let disposition = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    };
    // SAFETY: the target file and initialized disposition outlive the call.
    let status = unsafe {
        SetFileInformationByHandle(
            target.as_raw_handle(),
            FileDispositionInfoEx,
            (&disposition as *const FILE_DISPOSITION_INFO_EX).cast(),
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    };
    if status == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(true)
}

/// Atomically replaces a matching existing file relative to the pinned parent directory.
/// `false` means the expected hash or the pre-rename file identity no longer matched.
pub(crate) fn replace_file(
    parent: &File,
    leaf: &str,
    expected: &ContentHash,
    content: &[u8],
) -> io::Result<bool> {
    let installed = replace_existing_with_staged(parent, leaf, expected, |directory| {
        let mut staged = StagedFile::new(directory, content)?;
        staged.hash = Some(ContentHash::sha256(content));
        Ok(staged)
    })?;
    Ok(installed.is_some())
}

/// Streams an already prepared edit into same-parent staging, retaining bounded memory.
/// `None` means the existing hash or file identity no longer matched.
pub(crate) fn replace_file_from_reader<R: Read>(
    parent: &File,
    leaf: &str,
    expected: &ContentHash,
    content: &mut R,
) -> io::Result<Option<ContentHash>> {
    replace_existing_with_staged(parent, leaf, expected, |directory| {
        StagedFile::from_reader(directory, content)
    })
}

fn replace_existing_with_staged(
    parent: &File,
    leaf: &str,
    expected: &ContentHash,
    stage: impl FnOnce(&Dir) -> io::Result<StagedFile>,
) -> io::Result<Option<ContentHash>> {
    if !valid_file_component(leaf) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let directory = Dir::from_std_file(parent.try_clone()?);
    let mut target = open_existing_for_replace(&directory, leaf)?;
    let expected_identity = super::file_identity(&target)?;
    if file_hash(&mut target)? != *expected {
        return Ok(None);
    }

    let staged = stage(&directory)?;
    if access_descriptor(&staged.file)? != access_descriptor(&target)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "replacement would change the existing file's access controls",
        ));
    }
    let current = open_existing_for_replace(&directory, leaf)?;
    if super::file_identity(&current)? != expected_identity {
        return Ok(None);
    }
    let new_hash = staged.hash.clone().ok_or(io::ErrorKind::InvalidData)?;
    // The identity check and this pathname-based rename are separate NT operations. This is
    // guarded replacement, not atomic compare-and-swap against the expected hash or file ID.
    staged.publish(leaf, true)?;
    Ok(Some(new_hash))
}

fn file_hash(reader: &mut File) -> io::Result<ContentHash> {
    let mut digest = Sha256::new();
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(ContentHash::from_sha256_digest(digest.finalize().into()))
}

fn open_existing_for_replace(directory: &Dir, leaf: &str) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .access_mode(FILE_GENERIC_READ | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        // Deny new write handles, but allow delete sharing so the atomic rename can replace
        // this name while existing readers continue to use the old file object.
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
    let file = directory.open_with(leaf, &options)?.into_std();
    if !reject_reparse(file.metadata()?)?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

pub(crate) fn valid_file_component(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        || name.chars().any(|character| character < ' ')
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved_port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            ["1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³"].contains(&suffix)
        });
    !reserved_port
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
}

struct StagedFile {
    file: File,
    published: bool,
    hash: Option<ContentHash>,
}

impl StagedFile {
    fn new(directory: &Dir, content: &[u8]) -> io::Result<Self> {
        let mut staged = Self::open(directory)?;
        staged.file.write_all(content)?;
        staged.file.sync_all()?;
        Ok(staged)
    }

    fn open(directory: &Dir) -> io::Result<Self> {
        let name = format!(".hull-write-{}.tmp", uuid::Uuid::now_v7());
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No)
            .access_mode(FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | DELETE | SYNCHRONIZE)
            .share_mode(FILE_SHARE_READ);
        let staged = Self {
            file: directory.open_with(&name, &options)?.into_std(),
            published: false,
            hash: None,
        };
        if !reject_reparse(staged.file.metadata()?)?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(staged)
    }

    fn from_reader<R: Read>(directory: &Dir, content: &mut R) -> io::Result<Self> {
        let mut staged = Self::open(directory)?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 16 * 1024];
        loop {
            let count = content.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
            staged.file.write_all(&buffer[..count])?;
        }
        staged.file.sync_all()?;
        staged.hash = Some(ContentHash::from_sha256_digest(digest.finalize().into()));
        Ok(staged)
    }

    fn publish(mut self, leaf: &str, replace: bool) -> io::Result<()> {
        rename(&self.file, leaf, replace)?;
        self.published = true;
        Ok(())
    }
}

struct LocalAllocation(*mut c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: the security APIs allocate this buffer with LocalAlloc.
        unsafe { LocalFree(self.0) };
    }
}

fn access_descriptor(file: &File) -> io::Result<Vec<u16>> {
    let security =
        OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut descriptor = ptr::null_mut();
    // SAFETY: the file handle and output pointer are live. Only the allocated descriptor is needed.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            security,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let descriptor = LocalAllocation(descriptor);
    let mut sddl = ptr::null_mut();
    let mut length = 0;
    // SAFETY: descriptor is valid and the successful call allocates length UTF-16 units for sddl.
    if unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor.0,
            SDDL_REVISION_1,
            security,
            &mut sddl,
            &mut length,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let sddl = LocalAllocation(sddl.cast());
    // SAFETY: the allocated buffer is readable for the returned character count and remains live.
    Ok(unsafe { std::slice::from_raw_parts(sddl.0.cast::<u16>(), length as usize) }.to_vec())
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        if !self.published
            && let Err(error) = discard_unpublished_entry(&self.file)
        {
            tracing::debug!(
                os_error = ?error.raw_os_error(),
                "could not discard the staged file by handle"
            );
        }
    }
}

pub(crate) fn discard_unpublished_entry(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE,
    };
    // SAFETY: The staged handle has DELETE access and the disposition lives through the call.
    let deleted = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    };
    if deleted == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn publish_new_entry(file: &File, leaf: &str) -> io::Result<()> {
    if !valid_file_component(leaf) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    rename(file, leaf, false)
}

fn rename(file: &File, leaf: &str, replace: bool) -> io::Result<()> {
    let name = leaf.encode_utf16().collect::<Vec<_>>();
    let name_bytes = name.len() * size_of::<u16>();
    let total_bytes = offset_of!(FILE_RENAME_INFORMATION, FileName) + name_bytes;
    let length = u32::try_from(total_bytes).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut aligned = vec![0usize; total_bytes.div_ceil(size_of::<usize>())];
    let info = aligned.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    let (information_class, flags) = if replace {
        (
            FileRenameInformationEx,
            FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS,
        )
    } else {
        (FileRenameInformation, 0)
    };
    // SAFETY: The buffer is aligned and contains the header and the full UTF-16 leaf.
    // FileRenameInformation reads the zero low byte as ReplaceIfExists.
    unsafe {
        ptr::addr_of_mut!((*info).Anonymous).write(FILE_RENAME_INFORMATION_0 { Flags: flags });
        ptr::addr_of_mut!((*info).RootDirectory).write(ptr::null_mut());
        ptr::addr_of_mut!((*info).FileNameLength).write(name_bytes as u32);
        ptr::copy_nonoverlapping(
            name.as_ptr(),
            ptr::addr_of_mut!((*info).FileName).cast::<u16>(),
            name.len(),
        );
    }
    // SAFETY: This is a synchronous handle with DELETE access. NT interprets a single-component
    // name and null RootDirectory relative to the source handle's current parent directory.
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
        return Ok(());
    }
    // SAFETY: This function accepts an NTSTATUS value and has no pointer arguments.
    Err(io::Error::from_raw_os_error(unsafe {
        RtlNtStatusToDosError(status) as i32
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_WRITE;

    #[test]
    fn native_publication_keeps_an_existing_file_and_cleans_up() {
        let scratch = tempfile::tempdir().unwrap();
        let directory = Dir::open_ambient_dir(scratch.path(), cap_std::ambient_authority())
            .unwrap()
            .into_std_file();
        create_file(&directory, "résumé.txt", b"original").unwrap();
        let collision = create_file(&directory, "résumé.txt", b"second").unwrap_err();
        assert_eq!(collision.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read(scratch.path().join("résumé.txt")).unwrap(),
            b"original"
        );
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
    }

    #[test]
    fn guarded_replacement_keeps_readers_and_rejects_stale_or_missing_files() {
        use std::io::Read as _;
        use std::os::windows::fs::OpenOptionsExt;

        let scratch = tempfile::tempdir().unwrap();
        let directory = Dir::open_ambient_dir(scratch.path(), cap_std::ambient_authority())
            .unwrap()
            .into_std_file();
        let original = b"original project file";
        let replacement = b"updated project file";
        create_file(&directory, "guarded.txt", original).unwrap();
        let path = scratch.path().join("guarded.txt");
        let reader = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(&path)
            .unwrap();
        let writer = std::fs::OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(&path)
            .unwrap_err();
        assert_eq!(writer.raw_os_error(), Some(32));

        let expected = ContentHash::sha256(original);
        assert!(replace_file(&directory, "guarded.txt", &expected, replacement).unwrap());
        assert_eq!(fs::read(&path).unwrap(), replacement);
        let mut old_reader = reader;
        let mut old_bytes = Vec::new();
        old_reader.read_to_end(&mut old_bytes).unwrap();
        assert_eq!(old_bytes, original);

        let stale = ContentHash::sha256(b"stale bytes");
        assert!(!replace_file(&directory, "guarded.txt", &stale, b"must not install").unwrap());
        assert_eq!(fs::read(&path).unwrap(), replacement);
        let missing = replace_file(&directory, "missing.txt", &expected, b"no file").unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
    }

    #[test]
    fn streamed_guarded_replacement_hashes_output_and_preserves_bytes_on_conflict() {
        use std::io::Cursor;

        let scratch = tempfile::tempdir().unwrap();
        let directory = Dir::open_ambient_dir(scratch.path(), cap_std::ambient_authority())
            .unwrap()
            .into_std_file();
        let original = b"original\r\nfile\r\n";
        let replacement = b"edited\r\nfile\r\n";
        create_file(&directory, "streamed.txt", original).unwrap();
        let mut reader = Cursor::new(replacement);
        let installed = replace_file_from_reader(
            &directory,
            "streamed.txt",
            &ContentHash::sha256(original),
            &mut reader,
        )
        .unwrap();
        assert_eq!(installed, Some(ContentHash::sha256(replacement)));
        assert_eq!(
            fs::read(scratch.path().join("streamed.txt")).unwrap(),
            replacement
        );

        let mut stale_reader = Cursor::new(b"must stay absent".as_slice());
        let rejected = replace_file_from_reader(
            &directory,
            "streamed.txt",
            &ContentHash::sha256(b"stale"),
            &mut stale_reader,
        )
        .unwrap();
        assert_eq!(rejected, None);
        assert_eq!(
            fs::read(scratch.path().join("streamed.txt")).unwrap(),
            replacement
        );
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
    }

    #[test]
    fn rejects_windows_device_aliases() {
        for invalid in ["aux", "nul.txt", "lpt².txt", "path/leaf", "trailing."] {
            assert!(
                !valid_file_component(invalid),
                "unexpected leaf {invalid:?}"
            );
        }
        assert!(valid_file_component("account résumé.txt"));
    }
}
