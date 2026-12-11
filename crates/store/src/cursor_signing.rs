use crate::StoreError;
#[cfg(any(unix, windows))]
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
#[cfg(any(unix, windows))]
use hmac::{Hmac, KeyInit, Mac};
#[cfg(any(unix, windows))]
use sha2::Sha256;
#[cfg(unix)]
use std::{
    ffi::CString,
    fs::File,
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::Component,
};
#[cfg(not(windows))]
use std::{io, path::Path};

#[cfg(windows)]
mod windows;
#[cfg(all(test, windows))]
pub(crate) use windows::tests::private_test_directory;
#[cfg(windows)]
pub(super) use windows::{
    PinnedDataRoot, create_private_staging_directory, create_private_staging_file,
    prepare_data_root,
};

#[cfg(any(unix, windows))]
type CursorMac = Hmac<Sha256>;

#[cfg(any(unix, windows))]
const TASK_RESULT_CURSOR_DOMAIN: &[u8] = b"hull.task-result.cursor\0v3\0";
#[cfg(any(unix, windows))]
const KEY_LENGTH: usize = 32;
#[cfg(unix)]
const TEMPORARY_NAME_RANDOM_BYTES: usize = 16;
#[cfg(unix)]
const TEMPORARY_NAME_ATTEMPTS: usize = 8;
#[cfg(unix)]
pub(super) const KEY_SUFFIX: &str = ".task-result-cursor-key";

/// Pins the database directory and names its private cursor-signing sidecar.
pub(crate) struct CursorKeyFile {
    #[cfg(unix)]
    pub(super) directory: File,
    #[cfg(unix)]
    pub(super) name: CString,
    #[cfg(windows)]
    key_directory: windows::PinnedDatabaseKeyDirectory,
}

#[cfg(any(unix, windows))]
impl CursorKeyFile {
    /// Signs a task-result cursor payload with the per-database key.
    pub(crate) fn sign(&self, payload: &[u8]) -> Result<String, StoreError> {
        let key = self.load_or_create_key()?;
        let mut mac = CursorMac::new_from_slice(&key)
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::CursorSigningUnavailable))?;
        mac.update(TASK_RESULT_CURSOR_DOMAIN);
        mac.update(payload);
        Ok(URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
    }

    /// Verifies a task-result cursor payload with the per-database key.
    pub(crate) fn verify(&self, payload: &[u8], encoded_mac: &str) -> Result<(), StoreError> {
        let key = self.load_or_create_key()?;
        let supplied = URL_SAFE_NO_PAD
            .decode(encoded_mac)
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
        if supplied.len() != KEY_LENGTH {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
        let mut mac = CursorMac::new_from_slice(&key)
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::CursorSigningUnavailable))?;
        mac.update(TASK_RESULT_CURSOR_DOMAIN);
        mac.update(payload);
        mac.verify_slice(&supplied)
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))
    }
}

#[cfg(unix)]
impl CursorKeyFile {
    fn load_or_create_key(&self) -> Result<[u8; KEY_LENGTH], StoreError> {
        match self
            .read_key()
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::CursorSigningUnavailable))?
        {
            Some(key) => {
                self.directory.sync_all().map_err(|_| {
                    StoreError::Read(crate::ReadErrorKind::CursorSigningUnavailable)
                })?;
                Ok(key)
            }
            None => self
                .create_key()
                .map_err(|_| StoreError::Read(crate::ReadErrorKind::CursorSigningUnavailable)),
        }
    }

    fn read_key(&self) -> io::Result<Option<[u8; KEY_LENGTH]>> {
        // SAFETY: the directory is an open descriptor and name is NUL terminated.
        let descriptor = unsafe {
            libc::openat(
                self.directory.as_raw_fd(),
                self.name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if descriptor < 0 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(error)
            };
        }
        // SAFETY: openat returned a fresh descriptor which File owns from this point.
        let mut file = unsafe { File::from_raw_fd(descriptor) };
        validate_key_file(&file)?;
        let mut key = [0; KEY_LENGTH];
        file.read_exact(&mut key)?;
        let mut trailing = [0; 1];
        if file.read(&mut trailing)? != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "cursor key has trailing bytes",
            ));
        }
        Ok(Some(key))
    }

    fn create_key(&self) -> io::Result<[u8; KEY_LENGTH]> {
        let mut key = [0; KEY_LENGTH];
        getrandom::fill(&mut key).map_err(|_| io::Error::other("secure randomness unavailable"))?;
        let (temporary_name, mut temporary) = self.create_temporary_file()?;
        let result = self.write_and_install_key(&temporary_name, &mut temporary, &key);
        if result.is_err() {
            // Preserve the original write or install error if temporary cleanup also fails.
            drop(remove_temporary_file(
                &self.directory,
                &temporary_name,
                &temporary,
            ));
        }
        result
    }

    fn create_temporary_file(&self) -> io::Result<(CString, File)> {
        for _ in 0..TEMPORARY_NAME_ATTEMPTS {
            let mut random = [0; TEMPORARY_NAME_RANDOM_BYTES];
            getrandom::fill(&mut random)
                .map_err(|_| io::Error::other("secure randomness unavailable"))?;
            let name = temporary_name(&self.name, &random)?;
            // SAFETY: the directory is an open descriptor and name is NUL terminated. O_EXCL
            // creates a unique file; O_NOFOLLOW prevents following an attacker-supplied link.
            let descriptor = unsafe {
                libc::openat(
                    self.directory.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDWR
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if descriptor >= 0 {
                // SAFETY: openat returned a fresh descriptor which File now owns.
                return Ok((name, unsafe { File::from_raw_fd(descriptor) }));
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a unique cursor-key temporary file",
        ))
    }

    fn write_and_install_key(
        &self,
        temporary_name: &CString,
        temporary: &mut File,
        key: &[u8; KEY_LENGTH],
    ) -> io::Result<[u8; KEY_LENGTH]> {
        temporary.write_all(key)?;
        // SAFETY: temporary owns a valid open file descriptor.
        if unsafe { libc::fchmod(temporary.as_raw_fd(), 0o600) } != 0 {
            return Err(io::Error::last_os_error());
        }
        validate_key_file(temporary)?;
        temporary.sync_all()?;
        verify_named_file(&self.directory, temporary_name, temporary)?;
        self.install_temporary_key(temporary_name, temporary, key, |directory| {
            directory.sync_all()
        })
    }

    fn install_temporary_key(
        &self,
        temporary_name: &CString,
        temporary: &File,
        key: &[u8; KEY_LENGTH],
        sync_directory: impl Fn(&File) -> io::Result<()>,
    ) -> io::Result<[u8; KEY_LENGTH]> {
        // RENAME_EXCL atomically installs the complete file without replacing an existing key.
        // SAFETY: both names are NUL terminated and relative to the same open directory.
        let renamed = unsafe {
            libc::renameatx_np(
                self.directory.as_raw_fd(),
                temporary_name.as_ptr(),
                self.directory.as_raw_fd(),
                self.name.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        if renamed == 0 {
            verify_named_file(&self.directory, &self.name, temporary)?;
            sync_directory(&self.directory)?;
            return Ok(*key);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
        let existing = self
            .read_key()?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "cursor key disappeared"))?;
        remove_temporary_file(&self.directory, temporary_name, temporary)?;
        sync_directory(&self.directory)?;
        Ok(existing)
    }
}

#[cfg(unix)]
pub(super) fn open_directory(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "database directory is not absolute",
        ));
    }
    let mut directory = File::open("/")?;
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                let name = CString::new(name.as_bytes())
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid path"))?;
                // SAFETY: directory is an open descriptor and name is NUL terminated.
                let descriptor = unsafe {
                    libc::openat(
                        directory.as_raw_fd(),
                        name.as_ptr(),
                        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    )
                };
                if descriptor < 0 {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: openat returned a fresh descriptor which File now owns.
                directory = unsafe { File::from_raw_fd(descriptor) };
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "database directory contains an unsafe path component",
                ));
            }
        }
    }
    Ok(directory)
}

#[cfg(unix)]
fn temporary_name(
    final_name: &CString,
    random: &[u8; TEMPORARY_NAME_RANDOM_BYTES],
) -> io::Result<CString> {
    let mut name = final_name.as_bytes().to_vec();
    name.extend_from_slice(b".tmp.");
    for byte in random {
        name.push(hexadecimal_digit(byte >> 4));
        name.push(hexadecimal_digit(byte & 0x0f));
    }
    CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid key name"))
}

#[cfg(unix)]
fn hexadecimal_digit(nibble: u8) -> u8 {
    if nibble < 10 {
        b'0' + nibble
    } else {
        b'a' + nibble - 10
    }
}

#[cfg(unix)]
fn validate_key_file(file: &File) -> io::Result<()> {
    let metadata = file.metadata()?;
    let effective_user = unsafe { libc::geteuid() };
    if !metadata.is_file()
        || metadata.uid() != effective_user
        || metadata.len() != KEY_LENGTH as u64
        || metadata.mode() & 0o777 != 0o600
        || metadata.mode() & 0o7000 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cursor key file is unsafe",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn verify_named_file(directory: &File, name: &CString, expected: &File) -> io::Result<()> {
    // SAFETY: directory is an open descriptor and name is NUL terminated.
    let mut named: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: fstatat fills the plain C stat structure and does not follow the final symlink.
    if unsafe {
        libc::fstatat(
            directory.as_raw_fd(),
            name.as_ptr(),
            &mut named,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let expected = expected.metadata()?;
    if named.st_dev as u64 != expected.dev() || named.st_ino as u64 != expected.ino() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cursor key entry changed while opening",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn remove_temporary_file(directory: &File, name: &CString, expected: &File) -> io::Result<()> {
    match verify_named_file(directory, name, expected) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    // SAFETY: directory is an open descriptor and name is NUL terminated.
    if unsafe { libc::unlinkat(directory.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests;

pub(crate) fn unavailable() -> StoreError {
    if cfg!(any(unix, windows)) {
        StoreError::Read(crate::ReadErrorKind::CursorSigningUnavailable)
    } else {
        StoreError::UnsupportedPlatform("persistent task-result cursor signing")
    }
}

#[cfg(not(any(unix, windows)))]
impl CursorKeyFile {
    pub(crate) fn open_for_database(_database_path: &Path) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "persistent task-result cursor signing is not supported on this platform",
        ))
    }

    pub(crate) fn sign(&self, _payload: &[u8]) -> Result<String, StoreError> {
        Err(unavailable())
    }

    pub(crate) fn verify(&self, _payload: &[u8], _encoded_mac: &str) -> Result<(), StoreError> {
        Err(unavailable())
    }
}

#[cfg(all(test, not(any(unix, windows))))]
mod unsupported_tests {
    use super::*;

    #[test]
    fn unsupported_cursor_signing_preserves_existing_key_and_database() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("hull.sqlite");
        let key = directory.path().join("hull.sqlite.task-result-cursor-key");
        std::fs::write(&database, b"preserve database").unwrap();
        std::fs::write(&key, [0x42; 32]).unwrap();

        assert!(matches!(
            CursorKeyFile::open_for_database(&database),
            Err(error) if error.kind() == io::ErrorKind::Unsupported
        ));
        let signer = CursorKeyFile {};
        assert!(matches!(
            signer.sign(b"payload"),
            Err(StoreError::UnsupportedPlatform(_))
        ));
        assert!(matches!(
            signer.verify(b"payload", "untrusted tag"),
            Err(StoreError::UnsupportedPlatform(_))
        ));
        assert_eq!(std::fs::read(&database).unwrap(), b"preserve database");
        assert_eq!(std::fs::read(&key).unwrap(), [0x42; 32]);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
    }
}
